//! The ranked lists (feeds) storefronts publish, by marketplace
//! (`store_feeds`).
//!
//! A row is one feed as the storefront's last `listFeeds` answer named it.
//! Its entries are not stored here: they are the cached store call the
//! row's `call_key` names, one hit per entry with the feed's rank as its
//! `rank_hint` (see `docs/adr/storefront-feeds.md`).

use chrono::{DateTime, Utc};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder};

use super::{parse_dt, LibraryStore};
use crate::control_plane::batch;
use crate::entities::store_feeds;
use crate::error::{LibraryError, Result};

/// One feed a storefront publishes in one marketplace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreFeed {
    /// The storefront instance that publishes it: its plugin instance id,
    /// or its PluginKey when it has none.
    pub store_key: String,
    /// PluginKey of the storefront that publishes it.
    pub plugin_key: String,
    /// Marketplace the storefront was asked about (`us`, `uk`, …).
    pub marketplace: String,
    /// The storefront's id for the feed.
    pub feed_id: String,
    /// The feed's display title.
    pub title: String,
    /// A line under the title, when the feed has one.
    pub subtitle: Option<String>,
    /// `bestseller`, `deals`, `editorial`, `award` or `unspecified`.
    pub kind: String,
    /// Who publishes the list.
    pub attribution_label: String,
    /// The publisher's page for the list (`https://` only), when given.
    pub attribution_url: Option<String>,
    /// Key of the cached store call that holds the feed's entries.
    pub call_key: String,
    /// When the storefront named the feed.
    pub listed_at: DateTime<Utc>,
}

impl LibraryStore {
    /// Replaces the feeds the storefront instance `store_key` publishes in
    /// `marketplace` with `feeds`, in one atomic batch, keeping their order.
    ///
    /// # Arguments
    ///
    /// * `store_key` - The storefront instance (plugin instance id, or
    ///   PluginKey when it has none).
    /// * `marketplace` - The marketplace it was asked about.
    /// * `feeds` - Its current feeds, in its order; each must name the
    ///   same `store_key` and `marketplace`. Empty removes them all.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Invalid`] when a feed names another
    /// storefront or marketplace, or the database error.
    pub async fn replace_store_feeds(
        &self,
        store_key: &str,
        marketplace: &str,
        feeds: &[StoreFeed],
    ) -> Result<()> {
        if feeds
            .iter()
            .any(|f| f.store_key != store_key || f.marketplace != marketplace)
        {
            return Err(LibraryError::Invalid(
                "a store feed names another storefront or marketplace".into(),
            ));
        }
        let mut statements = vec![batch::exec(
            "DELETE FROM store_feeds WHERE store_key = ? AND marketplace = ?",
            vec![batch::text(store_key), batch::text(marketplace)],
        )];
        for (position, feed) in feeds.iter().enumerate() {
            let position = i64::try_from(position).unwrap_or(i64::MAX);
            statements.push(batch::exec(
                "INSERT INTO store_feeds (store_key, plugin_key, marketplace, feed_id, position, \
                 title, subtitle, kind, attribution_label, attribution_url, call_key, listed_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                vec![
                    batch::text(store_key),
                    batch::text(&feed.plugin_key),
                    batch::text(marketplace),
                    batch::text(&feed.feed_id),
                    batch::int(position),
                    batch::text(&feed.title),
                    batch::text_opt(feed.subtitle.as_deref()),
                    batch::text(&feed.kind),
                    batch::text(&feed.attribution_label),
                    batch::text_opt(feed.attribution_url.as_deref()),
                    batch::text(&feed.call_key),
                    batch::text(&feed.listed_at.to_rfc3339()),
                ],
            ));
        }
        let operation_id = format!("store-feeds-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(())
    }

    /// The feeds every storefront instance publishes in `marketplace`, by
    /// storefront and instance, then in each instance's own order.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn store_feeds(&self, marketplace: &str) -> Result<Vec<StoreFeed>> {
        let rows = store_feeds::Entity::find()
            .filter(store_feeds::Column::Marketplace.eq(marketplace))
            .order_by_asc(store_feeds::Column::PluginKey)
            .order_by_asc(store_feeds::Column::StoreKey)
            .order_by_asc(store_feeds::Column::Position)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(rows.into_iter().map(feed_of).collect())
    }

    /// The feeds the storefront instance `store_key` publishes in
    /// `marketplace`, in its order.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn store_feeds_of(
        &self,
        store_key: &str,
        marketplace: &str,
    ) -> Result<Vec<StoreFeed>> {
        let rows = store_feeds::Entity::find()
            .filter(store_feeds::Column::StoreKey.eq(store_key))
            .filter(store_feeds::Column::Marketplace.eq(marketplace))
            .order_by_asc(store_feeds::Column::Position)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(rows.into_iter().map(feed_of).collect())
    }
}

/// The [`StoreFeed`] a stored row reads as.
fn feed_of(m: store_feeds::Model) -> StoreFeed {
    StoreFeed {
        store_key: m.store_key,
        plugin_key: m.plugin_key,
        marketplace: m.marketplace,
        feed_id: m.feed_id,
        title: m.title,
        subtitle: m.subtitle,
        kind: m.kind,
        attribution_label: m.attribution_label,
        attribution_url: m.attribution_url,
        call_key: m.call_key,
        listed_at: parse_dt(&m.listed_at),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A feed of `plugin_key` in `us` named `feed_id`.
    fn feed(plugin_key: &str, feed_id: &str) -> StoreFeed {
        StoreFeed {
            store_key: plugin_key.into(),
            plugin_key: plugin_key.into(),
            marketplace: "us".into(),
            feed_id: feed_id.into(),
            title: format!("{feed_id} list"),
            subtitle: None,
            kind: "bestseller".into(),
            attribution_label: "The Times".into(),
            attribution_url: Some("https://lists.example/".into()),
            call_key: format!("key-{feed_id}"),
            listed_at: parse_dt("2026-12-09T00:00:00+00:00"),
        }
    }

    #[tokio::test]
    async fn two_instances_of_one_storefront_keep_their_own_feeds() {
        for profile in crate::test_support::Profile::ALL {
            let store = crate::test_support::sqlite::memory(profile)
                .await
                .into_store();
            let of = |store_key: &str, feed_id: &str| StoreFeed {
                store_key: store_key.into(),
                ..feed("lists", feed_id)
            };
            store
                .replace_store_feeds("instance-a", "us", &[of("instance-a", "top")])
                .await
                .unwrap();
            store
                .replace_store_feeds(
                    "instance-b",
                    "us",
                    &[of("instance-b", "top"), of("instance-b", "new")],
                )
                .await
                .unwrap();
            let a = store.store_feeds_of("instance-a", "us").await.unwrap();
            assert_eq!(a, [of("instance-a", "top")]);
            let b = store.store_feeds_of("instance-b", "us").await.unwrap();
            assert_eq!(b.len(), 2);
            assert_eq!(store.store_feeds("us").await.unwrap().len(), 3);
            let refused = store
                .replace_store_feeds("instance-a", "us", &[of("instance-b", "top")])
                .await;
            assert!(matches!(refused, Err(LibraryError::Invalid(_))));
        }
    }

    #[tokio::test]
    async fn feeds_are_replaced_whole_and_read_in_order() {
        for profile in crate::test_support::Profile::ALL {
            let store = crate::test_support::sqlite::memory(profile)
                .await
                .into_store();
            store
                .replace_store_feeds(
                    "b:store",
                    "us",
                    &[feed("b:store", "z"), feed("b:store", "a")],
                )
                .await
                .unwrap();
            store
                .replace_store_feeds("a:store", "us", &[feed("a:store", "x")])
                .await
                .unwrap();
            let all = store.store_feeds("us").await.unwrap();
            let ids: Vec<(&str, &str)> = all
                .iter()
                .map(|f| (f.plugin_key.as_str(), f.feed_id.as_str()))
                .collect();
            assert_eq!(ids, [("a:store", "x"), ("b:store", "z"), ("b:store", "a")]);
            assert_eq!(all[0], feed("a:store", "x"));
            assert!(store.store_feeds("uk").await.unwrap().is_empty());

            store
                .replace_store_feeds("b:store", "us", &[feed("b:store", "a")])
                .await
                .unwrap();
            let b = store.store_feeds_of("b:store", "us").await.unwrap();
            assert_eq!(b, [feed("b:store", "a")]);

            store
                .replace_store_feeds("b:store", "us", &[])
                .await
                .unwrap();
            assert!(store
                .store_feeds_of("b:store", "us")
                .await
                .unwrap()
                .is_empty());
            assert_eq!(store.store_feeds("us").await.unwrap().len(), 1);

            let wrong = store
                .replace_store_feeds("a:store", "us", &[feed("b:store", "a")])
                .await;
            assert!(matches!(wrong, Err(LibraryError::Invalid(_))), "{wrong:?}");
        }
    }
}
