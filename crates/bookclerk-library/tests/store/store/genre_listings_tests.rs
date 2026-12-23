use super::*;
use crate::store::catalog_listings::{CatalogListing, ListingDetail};
use bookclerk_resolve as resolve;

/// A pooled title of store `store` with its genre text and rating count.
fn title(
    store: &str,
    marketplace: Option<&str>,
    product: &str,
    genres: Option<&str>,
    ratings: Option<i64>,
) -> CatalogListing {
    CatalogListing {
        draft: resolve::ListingDraft {
            plugin_key: store.to_string(),
            marketplace: marketplace.map(str::to_string),
            product_id: product.to_string(),
            title: format!("Title {product}"),
            categories: genres.map(str::to_string),
            work_kind: Some(resolve::WorkKind::Book),
            expression_kind: Some(resolve::ExpressionKind::Narration),
            media_kind: Some(resolve::MediaKind::Audio),
            ..resolve::ListingDraft::default()
        },
        detail: ListingDetail {
            rating_count: ratings,
            subtitle: Some(format!("Part {product}")),
            ..ListingDetail::default()
        },
        offers: Vec::new(),
    }
}

/// A store's pooled listings of a genre come most rated first, under any
/// of the genre's names and its narrower genres, from the asked store and
/// marketplace alone.
#[tokio::test]
async fn a_genres_pooled_listings_come_most_rated_first() {
    for profile in crate::test_support::Profile::ALL {
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        let us = Some("us");
        let mut listings = vec![
            title("libro", us, "few", Some("Sci-Fi"), Some(3)),
            title(
                "libro",
                us,
                "most",
                Some("Fiction; Science Fiction"),
                Some(900),
            ),
            title(
                "libro",
                None,
                "anywhere",
                Some("Science Fiction & Fantasy > Science Fiction > Space Opera"),
                Some(50),
            ),
            title("libro", us, "short", Some("SF"), Some(45)),
            title("libro", us, "narrower", Some("Space Opera"), Some(40)),
            title("libro", us, "unrated", Some("SCIENCE FICTION"), None),
            title(
                "libro",
                us,
                "social",
                Some("Social Science; Fiction"),
                Some(999),
            ),
            title(
                "libro",
                us,
                "epic",
                Some(
                    "Kids > Science Fiction & Fantasy; Science Fiction & Fantasy > Fantasy > Epic",
                ),
                Some(999),
            ),
            CatalogListing {
                draft: resolve::ListingDraft {
                    expression_kind: Some(resolve::ExpressionKind::Text),
                    media_kind: Some(resolve::MediaKind::Ebook),
                    ..title("libro", us, "ebook", Some("Science Fiction"), Some(999)).draft
                },
                ..title("libro", us, "ebook", None, Some(999))
            },
            title("libro", us, "untagged", None, Some(999)),
            title(
                "libro",
                Some("uk"),
                "abroad",
                Some("Science Fiction"),
                Some(999),
            ),
            title("chirp", us, "elsewhere", Some("Science Fiction"), Some(999)),
        ];
        // Equal counts, more than the tightest profile reads in one page.
        listings.extend((0..9).map(|n| {
            title(
                "libro",
                us,
                &format!("tied-{n}"),
                Some("Science Fiction"),
                Some(7),
            )
        }));
        let ids = store.record_catalog_listings(&listings).await.unwrap().ids;
        assert!(ids.iter().all(Option::is_some), "{profile:?}");
        let found = store
            .pooled_genre_listings("libro", "us", "Science Fiction", 100)
            .await
            .unwrap();
        let products: Vec<&str> = found.iter().map(|l| l.product_id.as_str()).collect();
        assert_eq!(
            products[..4],
            ["most", "anywhere", "short", "narrower"],
            "{profile:?}"
        );
        assert!(products[4..13].iter().all(|p| p.starts_with("tied-")));
        assert_eq!(products[13..], ["few", "unrated"], "{profile:?}");
        assert!(found.iter().all(|l| l.work_id.is_some()), "{profile:?}");
        assert_eq!(found[0].subtitle.as_deref(), Some("Part most"));
        // The narrower genre holds only its own.
        let narrow = store
            .pooled_genre_listings("libro", "us", "space-opera", 100)
            .await
            .unwrap();
        let narrow: Vec<&str> = narrow.iter().map(|l| l.product_id.as_str()).collect();
        assert_eq!(narrow, ["anywhere", "narrower"], "{profile:?}");
        // The limit counts rows read, "social" among them.
        let few = store
            .pooled_genre_listings("libro", "us", "Science Fiction", 2)
            .await
            .unwrap();
        assert!(few.len() <= 2);
        assert!(store
            .pooled_genre_listings("libro", "us", "No Such Genre", 100)
            .await
            .unwrap()
            .is_empty());
    }
}

/// Every pattern fits the shortest pattern a database takes, and one
/// within another is left out.
#[test]
fn a_genres_patterns_are_short_and_none_covers_another() {
    assert_eq!(
        genre_patterns(&[
            "action",
            "action adventure",
            "action and adventure",
            "adventure"
        ]),
        ["%action%", "%adventure%"]
    );
    assert_eq!(
        genre_patterns(&["sf", "sci fi", "science fiction", "roman\u{e9}"]),
        ["%sf%", "%sci%fi%", "%science%fictio%"]
    );
    assert_eq!(genre_patterns(&["comics"]), ["%comic%s%"]);
    for concept in bookclerk_genres::Vocabulary::bundled().concepts() {
        let keys = genre_keys(bookclerk_genres::Vocabulary::bundled(), &concept.id);
        let patterns = genre_patterns(&keys);
        // Each is a bound value, with a few more in the statement.
        assert!(patterns.len() <= 60, "{}", concept.id.as_str());
        for pattern in patterns {
            assert!(pattern.len() <= 16, "{pattern}");
        }
    }
}
