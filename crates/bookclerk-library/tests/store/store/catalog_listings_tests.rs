use super::*;
use crate::entities::holdings;
use crate::store::discover::{CandidateRef, DiscoverSubject, SeedScope};
use sea_orm::PaginatorTrait as _;

/// An empty in-memory library with the host schema.
async fn store() -> LibraryStore {
    LibraryStore::from_connection(
        bookclerk_plugin_database_sqlite::open_memory()
            .await
            .unwrap(),
    )
}

/// A Libro.fm-style catalog title with an ISBN, an author and a narrator.
fn title(product: &str) -> CatalogListing {
    CatalogListing {
        draft: resolve::ListingDraft {
            plugin_key: String::from("libro"),
            marketplace: Some(String::from("us")),
            product_id: product.to_string(),
            title: format!("Title {product}"),
            identifiers: vec![(resolve::IdentifierScheme::Isbn, product.to_string(), None)],
            credits: vec![
                (
                    String::from("Ann Author"),
                    resolve::CreditRole::Author,
                    None,
                ),
                (
                    String::from("Ned Narrator"),
                    resolve::CreditRole::Narrator,
                    None,
                ),
            ],
            work_kind: Some(resolve::WorkKind::Book),
            expression_kind: Some(resolve::ExpressionKind::Narration),
            media_kind: Some(resolve::MediaKind::Audio),
            ..resolve::ListingDraft::default()
        },
        detail: ListingDetail {
            authors: Some(String::from("Ann Author")),
            narrators: Some(String::from("Ned Narrator")),
            description: Some(format!("About {product}.")),
            cover_url: Some(format!("https://covers.example/{product}.jpg")),
            rating_overall: Some(4.5),
            is_abridged: Some(false),
            ..ListingDetail::default()
        },
        offers: vec![ListingOffer {
            audience: OfferAudience::NonMember,
            price_cents: Some(1499),
            price_label: Some(String::from("$14.99")),
            currency: Some(String::from("USD")),
            terms: bookclerk_library::OfferTerms::default(),
            observed_at: Utc::now(),
        }],
    }
}

/// The pool says which recording each listed product is: a narration
/// and a full-cast dramatisation of one title are different
/// expressions, a product listed nowhere has none.
#[tokio::test]
async fn listed_products_name_their_recordings() {
    for profile in crate::test_support::Profile::ALL {
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        let narration = title("9780000000011");
        let mut drama = title("9780000000012");
        drama.draft.plugin_key = String::from("chirp");
        drama.draft.product_id = String::from("ga-12");
        drama.draft.title = narration.draft.title.clone();
        drama.draft.expression_kind = Some(resolve::ExpressionKind::Dramatisation);
        drama.draft.credits.truncate(1);
        // More listings than the tightest profile reads in one page.
        let mut listings = vec![narration, drama];
        listings.extend((20..26).map(|n| title(&format!("97800000000{n}"))));
        let ids = store.record_catalog_listings(&listings).await.unwrap().ids;
        assert!(ids.iter().all(Option::is_some), "{profile:?}");
        let pair = |key: &str, product: &str| ListedProduct::new(key, "us", product);
        let mut asked = vec![
            pair("libro", "9780000000011"),
            pair("chirp", "ga-12"),
            pair("chirp", "never-listed"),
            pair("libro", " 9780000000011 "),
        ];
        asked.extend((20..26).map(|n| pair("libro", &format!("97800000000{n}"))));
        let got = store.listing_expressions(&asked).await.unwrap();
        let narration = &got[&pair("libro", "9780000000011")];
        let drama = &got[&pair("chirp", "ga-12")];
        assert_eq!(narration.len(), 1, "{profile:?}");
        assert_eq!(drama.len(), 1, "{profile:?}");
        assert_ne!(narration, drama, "two recordings, two expressions");
        assert!(!got.contains_key(&pair("chirp", "never-listed")));
        // The product id is compared in its stored spelling.
        assert_eq!(&got[&pair("libro", " 9780000000011 ")], narration);
        assert_eq!(got.len(), 9, "every listed product answers ({profile:?})");
        assert!(store.listing_expressions(&[]).await.unwrap().is_empty());
    }
}

/// One product id that names a narration in one marketplace and a
/// dramatisation in another is placed by the marketplace it was seen
/// in; a marketplace that lists it nowhere (or none given) falls back
/// to every listing.
#[tokio::test]
async fn listed_products_are_placed_in_their_own_marketplace() {
    for profile in crate::test_support::Profile::ALL {
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        let mut us = title("9780000000031");
        us.draft.plugin_key = String::from("chirp");
        us.draft.product_id = String::from("shared-31");
        let mut uk = us.clone();
        uk.draft.marketplace = Some(String::from("uk"));
        uk.draft.expression_kind = Some(resolve::ExpressionKind::Dramatisation);
        uk.draft.credits.truncate(1);
        uk.draft.identifiers.clear();
        store.record_catalog_listings(&[us, uk]).await.unwrap();
        let asked = |market: &str| ListedProduct::new("chirp", market, "shared-31");
        let got = store
            .listing_expressions(&[asked("us"), asked("UK"), asked("ca"), asked("")])
            .await
            .unwrap();
        let us = &got[&asked("us")];
        let uk = &got[&asked("UK")];
        assert_eq!(us.len(), 1, "{profile:?}");
        assert_eq!(uk.len(), 1, "{profile:?}");
        assert_ne!(
            us, uk,
            "each marketplace names its own recording ({profile:?})"
        );
        let both: BTreeSet<String> = us.union(uk).cloned().collect();
        assert_eq!(
            got[&asked("ca")],
            both,
            "unlisted marketplace ({profile:?})"
        );
        assert_eq!(got[&asked("")], both, "unknown marketplace ({profile:?})");
    }
}

#[tokio::test]
async fn catalog_titles_resolve_into_the_pool_and_read_back() {
    let store = store().await;
    let mut bad = title("9780000000002");
    bad.draft.title = String::from("  ");
    let ids = store
        .record_catalog_listings(&[title("9780000000001"), bad])
        .await
        .unwrap()
        .ids;
    assert!(ids[1].is_none(), "a blank title is not a listing");
    let id = ids[0].clone().unwrap();
    let read = store
        .catalog_listings(&[id.clone(), id.clone()])
        .await
        .unwrap();
    assert_eq!(read.len(), 1);
    let got = &read[0];
    assert_eq!(got.product_id, "9780000000001");
    assert_eq!(got.title, "Title 9780000000001");
    assert_eq!(got.isbn.as_deref(), Some("9780000000001"));
    assert!(got.work_id.is_some(), "the resolver placed it in a work");
    assert!(got.expression_id.is_some(), "and in an expression");
    assert_eq!(
        got.detail.description.as_deref(),
        Some("About 9780000000001.")
    );
    assert_eq!(got.detail.is_abridged, Some(false));
    assert_eq!(got.detail.rating_overall, Some(4.5));
    let offer = got.offer(OfferAudience::NonMember).unwrap();
    assert_eq!(offer.price_cents, Some(1499));
    assert!(got.offer(OfferAudience::Member).is_none());
    assert_eq!(
        holdings::Entity::find().count(store.db()).await.unwrap(),
        0,
        "nobody holds a catalog listing"
    );
}

#[tokio::test]
async fn a_fresh_listing_keeps_its_text_and_takes_new_prices() {
    let store = store().await;
    let first = title("9780000000001");
    let id = store
        .record_catalog_listings(std::slice::from_ref(&first))
        .await
        .unwrap()
        .ids[0]
        .clone()
        .unwrap();
    let mut again = first;
    again.detail.description = Some(String::from("Changed."));
    again.offers = vec![ListingOffer {
        audience: OfferAudience::Member,
        price_cents: Some(999),
        price_label: None,
        currency: Some(String::from("USD")),
        terms: bookclerk_library::OfferTerms::default(),
        observed_at: Utc::now(),
    }];
    let again_id = store.record_catalog_listings(&[again]).await.unwrap().ids[0]
        .clone()
        .unwrap();
    assert_eq!(again_id, id);
    let got = store.catalog_listings(&[id]).await.unwrap().remove(0);
    assert_eq!(
        got.detail.description.as_deref(),
        Some("About 9780000000001.")
    );
    assert_eq!(
        got.offer(OfferAudience::Member).unwrap().price_cents,
        Some(999)
    );
    assert_eq!(
        got.offer(OfferAudience::NonMember).unwrap().price_cents,
        Some(1499)
    );
    // An older quote never overwrites a newer one.
    store
        .record_listing_offers(&[(
            got.id.clone(),
            ListingOffer {
                audience: OfferAudience::Member,
                price_cents: Some(1),
                price_label: None,
                currency: None,
                terms: bookclerk_library::OfferTerms::default(),
                observed_at: Utc::now() - chrono::Duration::days(3),
            },
        )])
        .await
        .unwrap();
    let got = store.catalog_listings(&[got.id]).await.unwrap().remove(0);
    assert_eq!(
        got.offer(OfferAudience::Member).unwrap().price_cents,
        Some(999)
    );
}

#[tokio::test]
async fn a_scan_of_a_catalog_listing_adds_only_the_holding() {
    let store = store().await;
    let catalog = title("9780000000001");
    let id = store
        .record_catalog_listings(std::slice::from_ref(&catalog))
        .await
        .unwrap()
        .ids[0]
        .clone()
        .unwrap();
    let listing = resolve::Listing::from_draft(&catalog.draft).unwrap();
    // A holding is only written for an account the library has.
    store
        .upsert_account(&listing.key.plugin_key, "a1", "us", None, true, "store")
        .await
        .unwrap();
    let holding = resolve::HoldingDraft {
        holder: resolve::Holder::Account(String::from("a1")),
        entitlement: resolve::Entitlement::Purchase,
        access: Some(resolve::HoldingAccess::Available),
        purchased_at: None,
    };
    let plan = store.record_listing(&listing, &holding).await.unwrap();
    assert_eq!(plan.listing.id, id);
    assert!(plan.holding_is_new);
    assert_eq!(holdings::Entity::find().count(store.db()).await.unwrap(), 1);
}

#[tokio::test]
async fn long_synopses_read_back_under_the_result_cap() {
    let store = store().await;
    let titles: Vec<CatalogListing> = (0..240)
        .map(|i| {
            let mut t = title(&format!("p{i:04}"));
            t.draft.identifiers.clear();
            t.detail.description = Some("x".repeat(3_000));
            t
        })
        .collect();
    let ids: Vec<String> = store
        .record_catalog_listings(&titles)
        .await
        .unwrap()
        .ids
        .into_iter()
        .map(Option::unwrap)
        .collect();
    let read = store.catalog_listings(&ids).await.unwrap();
    assert_eq!(read.len(), 240);
    assert_eq!(read[0].id, ids[0]);
    assert_eq!(read[239].id, ids[239]);
    assert!(read
        .iter()
        .all(|r| r.detail.description.as_ref().unwrap().len() == 3_000));
}

#[tokio::test]
async fn an_answer_touches_only_its_own_stale_listings() {
    use sea_orm::sea_query::Expr;
    let store = store().await;
    let libro = title("9780000000001");
    let mut chirp = title("9780000000001");
    chirp.draft.plugin_key = String::from("chirp");
    let ids = store
        .record_catalog_listings(&[libro, chirp.clone()])
        .await
        .unwrap()
        .ids;
    let old = "2000-01-01T00:00:00+00:00";
    store_listings::Entity::update_many()
        .col_expr(store_listings::Column::ObservedAt, Expr::value(old))
        .exec(store.db())
        .await
        .unwrap();
    // Chirp answers again; Libro.fm's listing with the same ISBN product
    // id is not touched.
    let again = store.record_catalog_listings(&[chirp]).await.unwrap();
    assert_eq!(again.unresolved, 0);
    let seen = |id: &Option<String>| {
        let id = id.clone().unwrap();
        let store = &store;
        async move {
            store_listings::Entity::find_by_id(id)
                .one(store.db())
                .await
                .unwrap()
                .unwrap()
                .observed_at
        }
    };
    assert_eq!(seen(&ids[0]).await, old, "another store's row stays old");
    assert_ne!(seen(&ids[1]).await, old, "the answer's own row is touched");
}

#[tokio::test]
async fn a_failed_resolution_fails_the_call_and_leaves_the_listing_stale() {
    use sea_orm::sea_query::Expr;
    use sea_orm::ConnectionTrait as _;
    let store = store().await;
    let listing = title("9780000000002");
    let id = store
        .record_catalog_listings(std::slice::from_ref(&listing))
        .await
        .unwrap()
        .ids[0]
        .clone()
        .unwrap();
    let old = "2000-01-01T00:00:00+00:00";
    store_listings::Entity::update_many()
        .col_expr(store_listings::Column::ObservedAt, Expr::value(old))
        .exec(store.db())
        .await
        .unwrap();
    // The resolver's snapshot read now fails: that is a failure of the
    // call, not a title skipped for concurrent writers.
    store
        .db()
        .execute_unprepared("DROP TABLE resolution_overrides")
        .await
        .unwrap();
    let refused = store.record_catalog_listings(&[listing]).await;
    assert!(refused.is_err(), "{refused:?}");
    // The row was touched away from the prune cutoff, but it is still
    // stale, so the next answer resolves it instead of reusing it.
    let seen = store_listings::Entity::find_by_id(id)
        .one(store.db())
        .await
        .unwrap()
        .unwrap()
        .observed_at;
    let seen = chrono::DateTime::parse_from_rfc3339(&seen).unwrap();
    let age = Utc::now().signed_duration_since(seen);
    assert!(age > CATALOG_LISTING_REFRESH, "still stale: {age}");
    assert!(
        age < chrono::Duration::days(2),
        "kept from the prune: {age}"
    );
}

#[tokio::test]
async fn only_unreferenced_old_listings_are_pruned() {
    let store = store().await;
    let ids: Vec<String> = store
        .record_catalog_listings(&[title("9780000000001"), title("9780000000002")])
        .await
        .unwrap()
        .ids
        .into_iter()
        .map(Option::unwrap)
        .collect();
    store
        .replace_discover_candidates(
            &DiscoverSubject::User(1),
            crate::CandidateStore::standalone("libro"),
            SeedScope::Own,
            &[CandidateRef {
                listing_id: ids[0].clone(),
                origin: String::new(),
                seed_title: None,
                seed_categories: None,
                starter_genre: None,
            }],
        )
        .await
        .unwrap();
    // Nothing is old enough yet.
    assert_eq!(
        store
            .prune_catalog_listings(Utc::now() - chrono::Duration::days(1))
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        store
            .prune_catalog_listings(Utc::now() + chrono::Duration::days(1))
            .await
            .unwrap(),
        1
    );
    let left = store.catalog_listings(&ids).await.unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].id, ids[0], "the candidate's listing stays");
    assert_eq!(
        listing_offers::Entity::find()
            .count(store.db())
            .await
            .unwrap(),
        1,
        "the pruned listing's offer went with it"
    );
}

/// Over its size budget, the pool loses its longest-unseen listings
/// nothing refers to, and never one a candidate names.
#[tokio::test]
async fn the_pool_keeps_its_size_budget_unseen_first() {
    use sea_orm::{ActiveModelTrait as _, Set};
    let store = store().await;
    let ids: Vec<String> = store
        .record_catalog_listings(&[
            title("9780000000001"),
            title("9780000000002"),
            title("9780000000003"),
            title("9780000000004"),
        ])
        .await
        .unwrap()
        .ids
        .into_iter()
        .map(Option::unwrap)
        .collect();
    // Seen long ago, in order: 0 (a candidate), 1, 2; 3 is fresh.
    for (index, days) in [(0usize, 40i64), (1, 30), (2, 20)] {
        let row = store_listings::Entity::find_by_id(ids[index].clone())
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        let mut row: store_listings::ActiveModel = row.into();
        row.observed_at = Set((Utc::now() - chrono::Duration::days(days)).to_rfc3339());
        row.update(store.db()).await.unwrap();
    }
    store
        .replace_discover_candidates(
            &DiscoverSubject::User(1),
            crate::CandidateStore::standalone("libro"),
            SeedScope::Own,
            &[CandidateRef {
                listing_id: ids[0].clone(),
                origin: String::new(),
                seed_title: None,
                seed_categories: None,
                starter_genre: None,
            }],
        )
        .await
        .unwrap();
    // Within budget: nothing goes.
    assert_eq!(store.prune_catalog_listings_over(4).await.unwrap(), 0);
    // One over: the oldest unreferenced one (1) goes, not the candidate.
    assert_eq!(store.prune_catalog_listings_over(3).await.unwrap(), 1);
    let left: Vec<String> = store
        .catalog_listings(&ids)
        .await
        .unwrap()
        .into_iter()
        .map(|l| l.id)
        .collect();
    assert!(
        left.contains(&ids[0]) && !left.contains(&ids[1]),
        "{left:?}"
    );
    // Far over: everything unreferenced goes, the candidate stays.
    assert_eq!(store.prune_catalog_listings_over(0).await.unwrap(), 2);
    let left = store.catalog_listings(&ids).await.unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].id, ids[0]);
}

/// The pool answers each product with its listing in the product's own
/// marketplace, else any marketplace's, and leaves out what it lacks.
#[tokio::test]
async fn pooled_products_prefer_their_own_marketplace() {
    let store = store().await;
    let mut uk = title("9780000000011");
    uk.draft.marketplace = Some(String::from("uk"));
    uk.draft.product_id = String::from("P-11");
    let mut us = title("9780000000011");
    us.draft.product_id = String::from("P-11");
    let ids: Vec<String> = store
        .record_catalog_listings(&[us, uk])
        .await
        .unwrap()
        .ids
        .into_iter()
        .map(Option::unwrap)
        .collect();
    let in_uk = ListedProduct::new("libro", "uk", "P-11");
    let in_ca = ListedProduct::new("libro", "ca", "P-11");
    let unknown = ListedProduct::new("libro", "us", "P-99");
    let other_store = ListedProduct::new("chirp", "us", "P-11");
    let pooled = store
        .pooled_products(&[
            in_uk.clone(),
            in_ca.clone(),
            unknown.clone(),
            other_store.clone(),
        ])
        .await
        .unwrap();
    assert_eq!(pooled[&in_uk].id, ids[1]);
    assert_eq!(pooled[&in_uk].marketplace, "uk");
    assert!(ids.contains(&pooled[&in_ca].id));
    assert!(!pooled.contains_key(&unknown));
    assert!(!pooled.contains_key(&other_store));
    assert!(store.pooled_products(&[]).await.unwrap().is_empty());
}

/// A wish names its pooled listing, keeps the browser's text on its own
/// rows and holds the listing back from pruning, under every profile.
#[tokio::test]
async fn a_wish_is_for_its_pooled_listing_and_keeps_it() {
    for profile in crate::test_support::Profile::ALL {
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        let listing_id = store
            .record_catalog_listings(&[title("9780000000003")])
            .await
            .unwrap()
            .ids[0]
            .clone()
            .unwrap();
        let record = store
            .catalog_listings(std::slice::from_ref(&listing_id))
            .await
            .unwrap()
            .remove(0);
        let work = crate::WishWork {
            work_id: record.work_id.clone().unwrap(),
            edition_id: Some(record.edition_id.clone()),
        };
        // The browser's title differs from the store's; the wish is still
        // for the listing's work, not one its text would find.
        let wish = crate::NewTitleRequest {
            uuid: None,
            identity_id: None,
            title: String::from("A browser title"),
            authors: None,
            asin: None,
            isbn: None,
            notes: None,
            status: crate::RequestStatus::Open,
            resolved_edition_id: None,
            cover_url: None,
        };
        let row = store
            .create_title_request_for(&wish, Some(&work), bookclerk_library::ChangeOrigin::Patron)
            .await
            .unwrap();
        let stored = crate::entities::title_requests::Entity::find_by_id(row.id)
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.work_id, work.work_id);
        assert_eq!(stored.edition_id, work.edition_id);
        // The queue entry names the wished edition and its recording, the
        // listing's own expression, so Discover prices the wish from it.
        let queue = store.list_global_request_queue().await.unwrap();
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].edition_id, work.edition_id);
        assert_eq!(queue[0].expression_id, record.expression_id);
        assert!(queue[0].expression_id.is_some());
        let source = crate::NewTitleRequestSource {
            source: String::from("libro"),
            product_id: String::from("9780000000003"),
            description: Some(String::from("The browser's blurb.")),
            listing_id: Some(listing_id.clone()),
            ..crate::NewTitleRequestSource::default()
        };
        store
            .upsert_title_request_sources(row.id, std::slice::from_ref(&source))
            .await
            .unwrap();
        // A later merge without a listing keeps the one already named.
        store
            .upsert_title_request_sources(
                row.id,
                &[crate::NewTitleRequestSource {
                    listing_id: None,
                    ..source
                }],
            )
            .await
            .unwrap();
        let named = crate::entities::title_request_sources::Entity::find()
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(named.listing_id.as_deref(), Some(listing_id.as_str()));
        // The browser's text stays on the wish; the pool keeps the store's.
        assert_eq!(named.description.as_deref(), Some("The browser's blurb."));
        assert_eq!(
            store
                .catalog_listings(std::slice::from_ref(&listing_id))
                .await
                .unwrap()[0]
                .detail
                .description
                .as_deref(),
            Some("About 9780000000003.")
        );
        // A listing a wish names is not pruned however old it is.
        assert_eq!(
            store
                .prune_catalog_listings(Utc::now() + chrono::Duration::days(30))
                .await
                .unwrap(),
            0
        );
    }
}

/// A Libro.fm quote of `cents` (usually $20 when `sale`), `hours` after the
/// first one.
fn quote(
    start: DateTime<Utc>,
    hours: i64,
    cents: i64,
    sale: bool,
) -> (ListedProduct, ListingOffer) {
    let offer = ListingOffer {
        audience: OfferAudience::NonMember,
        price_cents: Some(cents),
        price_label: None,
        currency: Some(String::from("USD")),
        terms: bookclerk_library::OfferTerms {
            regular_price_cents: sale.then_some(2_000),
            regular_price_label: sale.then(|| String::from("$20.00")),
            sale_ends_at: sale.then(|| start + chrono::Duration::days(9)),
            credit_price: Some(1),
            credit_sale: bookclerk_library::CreditSale::Accepted,
        },
        observed_at: start + chrono::Duration::hours(hours),
    };
    (ListedProduct::new("libro", "US", " 9780000000001"), offer)
}

/// An unchanged price is one stretch however often it is quoted; a change
/// starts another, also back to a price it had before; a late, older quote
/// changes nothing.
#[tokio::test]
async fn price_history_keeps_one_row_per_unchanged_stretch() {
    for profile in crate::test_support::Profile::ALL {
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        let mut listing = title("9780000000001");
        listing.offers.clear();
        let id = store.record_catalog_listings(&[listing]).await.unwrap().ids[0]
            .clone()
            .unwrap();
        let start = Utc::now() - chrono::Duration::days(30);
        for (hours, cents, sale) in [
            (0, 2_000, false),
            (24, 2_000, false),
            (48, 499, true),
            (72, 499, true),
            // Asked for again within the hour: the last-seen time stays.
            (72, 499, true),
            (96, 2_000, false),
            (30, 1, false),
        ] {
            store
                .record_product_offers(&[quote(start, hours, cents, sale)])
                .await
                .unwrap();
        }
        let history = store
            .price_history(std::slice::from_ref(&id))
            .await
            .unwrap();
        let hours = |at: DateTime<Utc>| (at - start).num_hours();
        let stretches: Vec<_> = history[&id]
            .iter()
            .map(|s| {
                (
                    hours(s.first_seen_at),
                    hours(s.last_seen_at),
                    s.price_cents,
                    s.regular_price_cents,
                )
            })
            .collect();
        assert_eq!(
            stretches,
            vec![
                (0, 24, Some(2_000), None),
                (48, 72, Some(499), Some(2_000)),
                (96, 96, Some(2_000), None),
            ],
            "{profile:?}"
        );
        assert!(history[&id].iter().all(|s| s.credit_price == Some(1)));
        let offer = store
            .catalog_listings(std::slice::from_ref(&id))
            .await
            .unwrap()[0]
            .offer(OfferAudience::NonMember)
            .cloned()
            .unwrap();
        assert_eq!(offer.price_cents, Some(2_000), "{profile:?}");
        assert_eq!(offer.terms.sale_ends_at, None, "the sale is over");
        assert_eq!(offer.terms.credit_price, Some(1));

        // Old prices go, the current ones stay.
        let later = start + chrono::Duration::days(bookclerk_library::PRICE_HISTORY_DAYS + 3);
        let pruned = store
            .prune_record_step(
                bookclerk_library::store::retention::RecordPruneStep::PriceHistory,
                later,
            )
            .await
            .unwrap();
        assert_eq!(pruned, 2, "{profile:?}");
        let left = store
            .price_history(std::slice::from_ref(&id))
            .await
            .unwrap();
        assert_eq!(left[&id].len(), 1, "{profile:?}");
    }
}

/// A member price the store stopped naming for a while, as during a public
/// sale, is two stretches although it came back the same; a quote written
/// late starts none, also within the hour the last-seen time may be behind.
#[tokio::test]
async fn price_history_breaks_where_a_price_was_not_named() {
    for profile in crate::test_support::Profile::ALL {
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        let mut listing = title("9780000000001");
        listing.offers.clear();
        let id = store.record_catalog_listings(&[listing]).await.unwrap().ids[0]
            .clone()
            .unwrap();
        let start = Utc::now() - chrono::Duration::days(30);
        for (minutes, everyone, member) in [
            (0, 2_000, Some(1_000)),
            (600, 2_000, Some(1_000)),
            (1_200, 500, None),
            (1_800, 2_000, Some(1_000)),
            (1_830, 2_000, Some(1_000)),
            // Asked for earlier, written later.
            (1_815, 100, Some(50)),
            (2_400, 2_000, Some(1_000)),
            // Everyone's price changes within the hour, the member's doesn't:
            // it was seen then too. The next quote leaves it out.
            (2_430, 1_500, Some(1_000)),
            (2_450, 500, None),
            // The member price comes, goes and comes back beside one price.
            (3_000, 500, Some(400)),
            (3_010, 500, Some(400)),
            (3_020, 500, None),
            (3_600, 500, None),
            (3_610, 500, Some(400)),
        ] {
            let (product, mut offer) = quote(start, 0, everyone, false);
            offer.observed_at = start + chrono::Duration::minutes(minutes);
            let member = member.map(|cents| {
                let price = ListingOffer {
                    audience: OfferAudience::Member,
                    price_cents: Some(cents),
                    ..offer.clone()
                };
                (product.clone(), price)
            });
            let mut offers = vec![(product, offer)];
            offers.extend(member);
            store.record_product_offers(&offers).await.unwrap();
        }
        let history = store
            .price_history(std::slice::from_ref(&id))
            .await
            .unwrap();
        let of = |audience| -> Vec<_> {
            let minutes = |at: DateTime<Utc>| (at - start).num_minutes();
            history[&id]
                .iter()
                .filter(|s| s.audience == audience)
                .map(|s| {
                    let (from, until) = (minutes(s.first_seen_at), minutes(s.last_seen_at));
                    (from, until, s.price_cents.unwrap())
                })
                .collect()
        };
        assert_eq!(
            of(OfferAudience::Member),
            vec![
                (0, 600, 1_000),
                (1_800, 2_430, 1_000),
                (3_000, 3_000, 400),
                (3_610, 3_610, 400),
            ],
            "{profile:?}"
        );
        assert_eq!(
            of(OfferAudience::NonMember),
            vec![
                (0, 600, 2_000),
                (1_200, 1_200, 500),
                (1_800, 2_400, 2_000),
                (2_430, 2_430, 1_500),
                (2_450, 2_450, 500),
                (3_000, 3_000, 500),
                (3_020, 3_600, 500),
                (3_610, 3_610, 500),
            ],
            "{profile:?}"
        );
    }
}

/// The sale and credit terms of a quote read back; a quote for a product the
/// pool doesn't list, or lists in another marketplace, is left out.
#[tokio::test]
async fn offers_are_kept_only_for_listed_products() {
    let store = store().await;
    let mut listing = title("9780000000001");
    listing.offers.clear();
    let id = store.record_catalog_listings(&[listing]).await.unwrap().ids[0]
        .clone()
        .unwrap();
    let now = Utc::now();
    let (product, offer) = quote(now, 0, 499, true);
    let elsewhere = ListedProduct {
        marketplace: String::from("uk"),
        ..product.clone()
    };
    let unknown = ListedProduct::new("libro", "us", "9999");
    store
        .record_product_offers(&[(elsewhere, offer.clone()), (unknown, offer.clone())])
        .await
        .unwrap();
    assert!(store
        .price_history(std::slice::from_ref(&id))
        .await
        .unwrap()
        .is_empty());

    store
        .record_product_offers(&[(product, offer.clone())])
        .await
        .unwrap();
    let record = store.catalog_listings(&[id]).await.unwrap().remove(0);
    let stored = record.offer(OfferAudience::NonMember).unwrap();
    assert_eq!(stored.terms, offer.terms);

    let expression = record.expression_id.unwrap();
    let priced = store
        .priced_listings_of_expressions(&[expression.clone(), String::from("none")])
        .await
        .unwrap();
    assert_eq!(priced.len(), 1);
    let rows = &priced[&expression];
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].product_id, "9780000000001");
    assert_eq!(rows[0].offers, record.offers);

    // The store stops selling it: a price quoted since stays, an older goes.
    let product = ListedProduct::new("libro", "us", "9780000000001");
    let elsewhere = ListedProduct::new("libro", "uk", "9780000000001");
    let current = |store: LibraryStore, id: String| async move {
        store
            .catalog_listings(&[id])
            .await
            .unwrap()
            .remove(0)
            .offers
    };
    let id = record.id;
    for (gone, at, left) in [
        (&elsewhere, now, 1),
        (&product, now - chrono::Duration::seconds(1), 1),
        (&product, now, 0),
    ] {
        store
            .forget_product_offers(std::slice::from_ref(gone), at)
            .await
            .unwrap();
        assert_eq!(current(store.clone(), id.clone()).await.len(), left);
    }
}
