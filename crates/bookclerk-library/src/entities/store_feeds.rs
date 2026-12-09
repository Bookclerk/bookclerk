//! SeaORM entity for the `store_feeds` table (composite primary key).

use sea_orm::entity::prelude::*;

/// One ranked list a storefront publishes in one marketplace
/// (`DeriveEntityModel`), as its last `listFeeds` answer named it.
///
/// The feed's entries are the cached store call [`Model::call_key`] names
/// (`discover_store_calls` / `discover_store_call_hits`), each hit carrying
/// the feed's rank as its `rank_hint`.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "store_feeds")]
pub struct Model {
    /// The storefront instance that publishes the feed: its plugin
    /// instance id, or its PluginKey when it has none. Two instances of one
    /// storefront may publish different feeds.
    #[sea_orm(primary_key, auto_increment = false)]
    pub store_key: String,
    /// Storefront plugin id (`chirp`), the candidates' `source`; it names
    /// the feed's shelf.
    pub source: String,
    /// PluginKey of the storefront that publishes the feed.
    pub plugin_key: String,
    /// Marketplace the storefront was asked about (`us`, `uk`, …).
    #[sea_orm(primary_key, auto_increment = false)]
    pub marketplace: String,
    /// The storefront's id for the feed.
    #[sea_orm(primary_key, auto_increment = false)]
    pub feed_id: String,
    /// 0-based place of the feed in the storefront's `listFeeds` answer.
    pub position: i64,
    /// The feed's display title, which heads its Discover shelf.
    pub title: String,
    /// A line under the title, when the feed has one.
    pub subtitle: Option<String>,
    /// `bestseller`, `deals`, `editorial`, `award` or `unspecified`.
    pub kind: String,
    /// Who publishes the list, shown with it.
    pub attribution_label: String,
    /// The publisher's page for the list (`https://` only), when given.
    pub attribution_url: Option<String>,
    /// How often the list changes, in hours, as the storefront declared it
    /// (`refreshEveryHours`); `None` means daily.
    pub refresh_hours: Option<i64>,
    /// SHA-256 hex key of the cached store call holding the entries.
    pub call_key: String,
    /// RFC 3339 time of the `listFeeds` answer this row comes from.
    pub listed_at: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
