//! SeaORM entity for `cover_sources`: which image a cover address served
//! when it was last processed (`store::cover_fingerprints`).

use sea_orm::entity::prelude::*;

/// Row shape for one cover address.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "cover_sources")]
pub struct Model {
    /// Lowercase hex SHA-256 of the cover's address (the cover cache key).
    #[sea_orm(primary_key, auto_increment = false)]
    pub url_sha256: String,
    /// The `cover_fingerprints` row of the image the address served.
    pub image_sha256: String,
    /// RFC 3339 time the address was last processed.
    pub seen_at: String,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
