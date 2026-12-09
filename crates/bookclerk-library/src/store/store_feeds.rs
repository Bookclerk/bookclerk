//! The ranked lists (feeds) storefronts publish, by marketplace
//! (`store_feeds`).
//!
//! A row is one feed as the storefront's last `listFeeds` answer named it.
//! Its entries are not stored here: they are the cached store call the
//! row's `call_key` names, one hit per entry with the feed's rank as its
//! `rank_hint` (see `docs/adr/storefront-feeds.md`).

use chrono::{DateTime, Utc};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

use super::keyset::read_keyset;
use super::{parse_dt, LibraryStore};
use crate::control_plane::batch;
use crate::entities::{store_feed_lists, store_feeds};
use crate::error::{LibraryError, Result};

/// One feed a storefront publishes in one marketplace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreFeed {
    /// The storefront instance that publishes it: its plugin instance id,
    /// or its PluginKey when it has none.
    pub store_key: String,
    /// Storefront plugin id (`chirp`), the candidates' `source`.
    pub source: String,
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
    /// How often the list changes, in hours, as the storefront declared it;
    /// `None` means daily.
    pub refresh_hours: Option<u32>,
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
    /// * `listed_at` - When the storefront answered, kept even when it
    ///   named no feeds ([`Self::store_feeds_listed_at`]).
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
        listed_at: DateTime<Utc>,
    ) -> Result<()> {
        if feeds
            .iter()
            .any(|f| f.store_key != store_key || f.marketplace != marketplace)
        {
            return Err(LibraryError::Invalid(
                "a store feed names another storefront or marketplace".into(),
            ));
        }
        let mut statements = vec![
            batch::exec(
                "DELETE FROM store_feeds WHERE store_key = ? AND marketplace = ?",
                vec![batch::text(store_key), batch::text(marketplace)],
            ),
            batch::exec(
                "DELETE FROM store_feed_lists WHERE store_key = ? AND marketplace = ?",
                vec![batch::text(store_key), batch::text(marketplace)],
            ),
            batch::exec(
                "INSERT INTO store_feed_lists (store_key, marketplace, listed_at) \
                 VALUES (?, ?, ?)",
                vec![
                    batch::text(store_key),
                    batch::text(marketplace),
                    batch::text(&listed_at.to_rfc3339()),
                ],
            ),
        ];
        for (position, feed) in feeds.iter().enumerate() {
            let position = i64::try_from(position).unwrap_or(i64::MAX);
            statements.push(batch::exec(
                "INSERT INTO store_feeds (store_key, source, plugin_key, marketplace, feed_id, \
                 position, title, subtitle, kind, attribution_label, attribution_url, \
                 refresh_hours, call_key, listed_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                vec![
                    batch::text(store_key),
                    batch::text(&feed.source),
                    batch::text(&feed.plugin_key),
                    batch::text(marketplace),
                    batch::text(&feed.feed_id),
                    batch::int(position),
                    batch::text(&feed.title),
                    batch::text_opt(feed.subtitle.as_deref()),
                    batch::text(&feed.kind),
                    batch::text(&feed.attribution_label),
                    batch::text_opt(feed.attribution_url.as_deref()),
                    batch::int_opt(feed.refresh_hours.map(i64::from)),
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
    /// Read in keyset pages within the database plugin's result limits, so
    /// many feeds with long attribution URLs still read on the smallest
    /// profile; a short list takes one page.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn store_feeds(&self, marketplace: &str) -> Result<Vec<StoreFeed>> {
        let rows = read_keyset(
            self,
            store_feeds::Entity::find().filter(store_feeds::Column::Marketplace.eq(marketplace)),
            &[
                store_feeds::Column::PluginKey,
                store_feeds::Column::StoreKey,
                store_feeds::Column::Position,
                store_feeds::Column::FeedId,
            ],
        )
        .await?;
        Ok(rows.into_iter().map(feed_of).collect())
    }

    /// The feeds the storefront instance `store_key` publishes in
    /// `marketplace`, in its order, read in keyset pages as
    /// [`LibraryStore::store_feeds`] reads them.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn store_feeds_of(
        &self,
        store_key: &str,
        marketplace: &str,
    ) -> Result<Vec<StoreFeed>> {
        let rows = read_keyset(
            self,
            store_feeds::Entity::find()
                .filter(store_feeds::Column::StoreKey.eq(store_key))
                .filter(store_feeds::Column::Marketplace.eq(marketplace)),
            &[store_feeds::Column::Position, store_feeds::Column::FeedId],
        )
        .await?;
        Ok(rows.into_iter().map(feed_of).collect())
    }
}

impl LibraryStore {
    /// When the storefront instance `store_key` last answered `listFeeds`
    /// in `marketplace`, whether or not it named any feeds; `None` when it
    /// never has.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn store_feeds_listed_at(
        &self,
        store_key: &str,
        marketplace: &str,
    ) -> Result<Option<DateTime<Utc>>> {
        let row =
            store_feed_lists::Entity::find_by_id((store_key.to_string(), marketplace.to_string()))
                .one(&self.db)
                .await
                .map_err(LibraryError::Orm)?;
        Ok(row.map(|m| parse_dt(&m.listed_at)))
    }
}

/// The [`StoreFeed`] a stored row reads as.
fn feed_of(m: store_feeds::Model) -> StoreFeed {
    StoreFeed {
        store_key: m.store_key,
        source: m.source,
        plugin_key: m.plugin_key,
        marketplace: m.marketplace,
        feed_id: m.feed_id,
        title: m.title,
        subtitle: m.subtitle,
        kind: m.kind,
        attribution_label: m.attribution_label,
        attribution_url: m.attribution_url,
        refresh_hours: m.refresh_hours.and_then(|h| u32::try_from(h).ok()),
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
            source: "lists".into(),
            plugin_key: plugin_key.into(),
            marketplace: "us".into(),
            feed_id: feed_id.into(),
            title: format!("{feed_id} list"),
            subtitle: None,
            kind: "bestseller".into(),
            attribution_label: "The Times".into(),
            attribution_url: Some("https://lists.example/".into()),
            refresh_hours: Some(168),
            call_key: format!("key-{feed_id}"),
            listed_at: parse_dt("2026-12-09T00:00:00+00:00"),
        }
    }

    /// The time the tests' storefronts answer `listFeeds`.
    fn at() -> DateTime<Utc> {
        parse_dt("2026-12-09T00:00:00+00:00")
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
                .replace_store_feeds("instance-a", "us", &[of("instance-a", "top")], at())
                .await
                .unwrap();
            store
                .replace_store_feeds(
                    "instance-b",
                    "us",
                    &[of("instance-b", "top"), of("instance-b", "new")],
                    at(),
                )
                .await
                .unwrap();
            let a = store.store_feeds_of("instance-a", "us").await.unwrap();
            assert_eq!(a, [of("instance-a", "top")]);
            let b = store.store_feeds_of("instance-b", "us").await.unwrap();
            assert_eq!(b.len(), 2);
            assert_eq!(store.store_feeds("us").await.unwrap().len(), 3);
            let refused = store
                .replace_store_feeds("instance-a", "us", &[of("instance-b", "top")], at())
                .await;
            assert!(matches!(refused, Err(LibraryError::Invalid(_))));
        }
    }

    #[tokio::test]
    async fn many_feeds_with_long_urls_read_under_every_profile() {
        for profile in crate::test_support::Profile::ALL {
            let store = crate::test_support::sqlite::memory(profile)
                .await
                .into_store();
            let long = format!("https://lists.example/{}", "a".repeat(2000));
            for instance in ["instance-a", "instance-b"] {
                let feeds: Vec<StoreFeed> = (0..32)
                    .map(|n| StoreFeed {
                        store_key: instance.into(),
                        attribution_url: Some(long.clone()),
                        ..feed("lists", &format!("feed-{n:02}"))
                    })
                    .collect();
                store
                    .replace_store_feeds(instance, "us", &feeds, at())
                    .await
                    .unwrap();
            }
            let all = store.store_feeds("us").await.unwrap();
            assert_eq!(all.len(), 64, "{profile:?}");
            assert_eq!(all[0].store_key, "instance-a");
            assert_eq!(all[0].feed_id, "feed-00");
            assert_eq!(all[63].store_key, "instance-b");
            assert_eq!(all[63].feed_id, "feed-31");
            let b = store.store_feeds_of("instance-b", "us").await.unwrap();
            assert_eq!(b.len(), 32, "{profile:?}");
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
                    at(),
                )
                .await
                .unwrap();
            store
                .replace_store_feeds("a:store", "us", &[feed("a:store", "x")], at())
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
                .replace_store_feeds("b:store", "us", &[feed("b:store", "a")], at())
                .await
                .unwrap();
            let b = store.store_feeds_of("b:store", "us").await.unwrap();
            assert_eq!(b, [feed("b:store", "a")]);

            store
                .replace_store_feeds("b:store", "us", &[], at())
                .await
                .unwrap();
            assert!(store
                .store_feeds_of("b:store", "us")
                .await
                .unwrap()
                .is_empty());
            assert_eq!(store.store_feeds("us").await.unwrap().len(), 1);
            // An answer naming no feeds is still remembered as an answer.
            assert_eq!(
                store.store_feeds_listed_at("b:store", "us").await.unwrap(),
                Some(at())
            );
            assert_eq!(
                store.store_feeds_listed_at("b:store", "uk").await.unwrap(),
                None
            );

            let wrong = store
                .replace_store_feeds("a:store", "us", &[feed("b:store", "a")], at())
                .await;
            assert!(matches!(wrong, Err(LibraryError::Invalid(_))), "{wrong:?}");
        }
    }
}
