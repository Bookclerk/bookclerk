//! Reads through the proxy under every test profile (#854).

use super::*;
use crate::entities::store_listings;
use crate::test_support::{sqlite, Profile};
use sea_orm::{ConnectionTrait, FromQueryResult, Statement};

/// Two columns whose `SELECT` order is the reverse of their name order.
#[derive(Debug, PartialEq, Eq, FromQueryResult)]
struct TitleAndProductId {
    /// `store_listings.title`, selected first.
    title: String,
    /// `store_listings.product_id`, selected second and sorted first by
    /// name.
    product_id: String,
}

/// Seeds one title whose listing's `title` and `product_id` cannot be
/// confused.
async fn seeded(profile: Profile) -> crate::test_support::ProfileStore {
    let kit = sqlite::memory(profile).await;
    let store = kit.store();
    store
        .upsert_account("audible", "acct", "us", None, false, "audible")
        .await
        .unwrap();
    let book = crate::NewBook::minimal("the-product", "acct", "us", "the-title");
    store.upsert_book(&book).await.unwrap();
    kit
}

/// The hazard itself: a positional read of the proxy row sees the
/// columns sorted by name. If SeaORM ever keeps `SELECT` order this
/// fails, and the lint can be revisited.
#[tokio::test]
async fn the_proxy_row_is_ordered_by_name_not_by_select_order() {
    for profile in Profile::ALL {
        let kit = seeded(profile).await;
        let row = kit
            .connection()
            .query_one_raw(Statement::from_string(
                kit.connection().get_database_backend(),
                "SELECT title, product_id FROM store_listings",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            row.column_names(),
            ["product_id", "title"],
            "{}",
            profile.name()
        );
        #[allow(clippy::disallowed_methods)]
        let first: String = row.try_get_by_index(0).unwrap();
        assert_eq!(first, "the-product", "{}", profile.name());
    }
}

/// Reading several columns by name returns each in its own field.
#[tokio::test]
async fn a_from_query_result_struct_reads_out_of_order_columns_by_name() {
    for profile in Profile::ALL {
        let kit = seeded(profile).await;
        let rows = store_listings::Entity::find()
            .select_only()
            .column(store_listings::Column::Title)
            .column(store_listings::Column::ProductId)
            .into_model::<TitleAndProductId>()
            .all(kit.connection())
            .await
            .unwrap();
        assert_eq!(
            rows,
            [TitleAndProductId {
                title: "the-title".into(),
                product_id: "the-product".into(),
            }],
            "{}",
            profile.name()
        );
    }
}

/// `into_column` reads the named column even when another column was
/// selected first and sorts before it.
#[tokio::test]
async fn into_column_replaces_earlier_columns() {
    for profile in Profile::ALL {
        let kit = seeded(profile).await;
        let titles: Vec<String> = store_listings::Entity::find()
            .select_only()
            .column(store_listings::Column::ProductId)
            .into_column(store_listings::Column::Title)
            .all(kit.connection())
            .await
            .unwrap();
        assert_eq!(titles, ["the-title"], "{}", profile.name());
    }
}

/// `only_column` reads a one-column row and refuses a wider one.
#[tokio::test]
async fn only_column_refuses_a_row_with_several_columns() {
    for profile in Profile::ALL {
        let kit = seeded(profile).await;
        let backend = kit.connection().get_database_backend();
        let one = kit
            .connection()
            .query_one_raw(Statement::from_string(
                backend,
                "SELECT COUNT(*) FROM store_listings",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(only_column::<i64>(&one).unwrap(), 1, "{}", profile.name());
        let two = kit
            .connection()
            .query_one_raw(Statement::from_string(
                backend,
                "SELECT title, product_id FROM store_listings",
            ))
            .await
            .unwrap()
            .unwrap();
        let err = only_column::<String>(&two).unwrap_err();
        assert!(
            err.to_string().contains("product_id, title"),
            "{}: {err}",
            profile.name()
        );
    }
}
