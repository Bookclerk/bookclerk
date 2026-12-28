//! A listing's series siblings come from the pool alone, at one store, in
//! series order and in the listing's track and marketplace.

use bookclerk_resolve as resolve;
use sea_orm::{
    ActiveModelTrait as _, ActiveValue::Set, ColumnTrait as _, EntityTrait as _,
    IntoActiveModel as _, QueryFilter as _,
};

use crate::entities::{series_entries, store_listings};
use crate::test_support::Profile;
use crate::LibraryStore;

/// Book `n` of The Expanse at `store`'s US marketplace, recorded as `kind`.
fn book(store: &str, product: &str, n: u32, kind: resolve::ExpressionKind) -> resolve::Listing {
    book_in(store, "us", product, n, kind)
}

/// Book `n` of The Expanse at `store`'s `market`, recorded as `kind`.
fn book_in(
    store: &str,
    market: &str,
    product: &str,
    n: u32,
    kind: resolve::ExpressionKind,
) -> resolve::Listing {
    let draft = resolve::ListingDraft {
        plugin_key: store.into(),
        marketplace: Some(market.into()),
        product_id: product.into(),
        work_kind: Some(resolve::WorkKind::Book),
        expression_kind: Some(kind),
        media_kind: Some(resolve::MediaKind::Audio),
        title: format!("Expanse {n}"),
        series: vec![("The Expanse".into(), Some(n.to_string()))],
        store_ids: vec![resolve::DraftStoreId {
            kind: Some(resolve::StoreEntityKind::Series),
            name: "The Expanse".into(),
            value: "SERIES1".into(),
        }],
        ..resolve::ListingDraft::default()
    };
    resolve::Listing::from_draft(&draft).unwrap()
}

/// The pool id of `store`'s listing `product`.
async fn id_of(store: &LibraryStore, plugin_key: &str, product: &str) -> String {
    store_listings::Entity::find()
        .filter(store_listings::Column::PluginKey.eq(plugin_key))
        .filter(store_listings::Column::ProductId.eq(product))
        .one(store.db())
        .await
        .unwrap()
        .expect("listing")
        .id
}

#[tokio::test]
async fn siblings_are_read_in_series_order_at_one_store_and_track() {
    use resolve::ExpressionKind::{Dramatisation, Narration};
    for profile in Profile::ALL {
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        // Recorded out of order: the series position orders them.
        for listing in [
            book("audible", "B000000003", 3, Narration),
            book("audible", "B000000001", 1, Narration),
            book("audible", "B000000002", 2, Narration),
            book("audible", "B000000022", 2, Dramatisation),
            book("chirp", "C4", 4, Narration),
            // Only in the UK: never a sibling of a US listing.
            book_in("audible", "uk", "B000000005", 5, Narration),
        ] {
            store.record_catalog_listing(&listing).await.unwrap();
        }
        let first = id_of(&store, "audible", "B000000001").await;
        let second = id_of(&store, "audible", "B000000002").await;
        let third = id_of(&store, "audible", "B000000003").await;
        let siblings = store
            .series_sibling_listings(std::slice::from_ref(&first), "audible", 10)
            .await
            .unwrap();
        assert_eq!(
            siblings.get(&first),
            Some(&vec![second.clone(), third.clone()]),
            "{profile:?}"
        );
        let capped = store
            .series_sibling_listings(std::slice::from_ref(&first), "audible", 1)
            .await
            .unwrap();
        assert_eq!(capped.get(&first), Some(&vec![second]), "{profile:?}");
        // No book of the series at a store that has none of it.
        assert!(store
            .series_sibling_listings(std::slice::from_ref(&first), "libro", 10)
            .await
            .unwrap()
            .is_empty());
        assert!(store
            .series_sibling_listings(&[], "audible", 10)
            .await
            .unwrap()
            .is_empty());
    }
}

/// A book the series numbers otherwise in the listing's language stands
/// where that language puts it, not where a copy with no language does.
#[tokio::test]
async fn siblings_stand_where_the_listings_language_places_them() {
    for profile in Profile::ALL {
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        for (product, n) in [("B1", 1), ("B2", 2), ("B4", 4)] {
            let mut listing = book("audible", product, n, resolve::ExpressionKind::Narration);
            listing.language = Some("en".into());
            store.record_catalog_listing(&listing).await.unwrap();
        }
        let fourth = series_entries::Entity::find()
            .filter(series_entries::Column::Position.eq("4"))
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(fourth.language, "en", "{profile:?}");
        let mut anywhere = fourth.into_active_model().reset_all();
        anywhere.language = Set(String::new());
        anywhere.position = Set(Some("1".into()));
        anywhere.sort_position = Set(Some(1.0));
        anywhere.insert(store.db()).await.unwrap();
        let first = id_of(&store, "audible", "B1").await;
        let second = id_of(&store, "audible", "B2").await;
        let siblings = store
            .series_sibling_listings(std::slice::from_ref(&first), "audible", 1)
            .await
            .unwrap();
        assert_eq!(siblings.get(&first), Some(&vec![second]), "{profile:?}");
    }
}
