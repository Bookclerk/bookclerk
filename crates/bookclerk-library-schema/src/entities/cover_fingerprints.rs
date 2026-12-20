//! SeaORM entity for `cover_fingerprints`: each processed cover image's
//! perceptual hash, with its four 16-bit bands for near-duplicate lookup
//! (`store::cover_fingerprints`).

use sea_orm::entity::prelude::*;

/// Row shape for one image's fingerprint.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "cover_fingerprints")]
pub struct Model {
    /// Lowercase hex SHA-256 of the image the hash was computed from.
    #[sea_orm(primary_key, auto_increment = false)]
    pub image_sha256: String,
    /// The 64-bit perceptual hash, its bits read as a signed integer.
    pub fingerprint: i64,
    /// Bits 0 to 15 of the hash, 0 to 65535.
    pub band0: i64,
    /// Bits 16 to 31 of the hash, 0 to 65535.
    pub band1: i64,
    /// Bits 32 to 47 of the hash, 0 to 65535.
    pub band2: i64,
    /// Bits 48 to 63 of the hash, 0 to 65535.
    pub band3: i64,
    /// Width of the decoded image, in pixels; at least one.
    pub width: i64,
    /// Height of the decoded image, in pixels; at least one.
    pub height: i64,
    /// RFC 3339 time the hash was computed.
    pub computed_at: String,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
