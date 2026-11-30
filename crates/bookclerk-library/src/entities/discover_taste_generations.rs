//! SeaORM entity for the `discover_taste_generations` table (composite primary key).

use sea_orm::entity::prelude::*;

/// One immutable write of a subject's Discover taste (`DeriveEntityModel`):
/// what the subject's books, listening and wishes say they like, computed
/// by the candidate fetch so a ranking reads it instead of the whole
/// library. Becomes the subject's taste when `discover_tastes` names it.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "discover_taste_generations")]
pub struct Model {
    /// Discover subject the taste belongs to (`discover_tastes.subject_key`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub subject_key: String,
    /// Random id of this write, never reused.
    #[sea_orm(primary_key, auto_increment = false)]
    pub generation: String,
    /// The taste as JSON (`bookclerk_discover::StoredTaste`).
    pub taste_json: String,
    /// Which seeds the taste comes from: `own` or `household`.
    pub seed_scope: String,
    /// RFC 3339 timestamp when the taste was computed.
    pub computed_at: String,
    /// Opaque digest of the inputs the builder read, as the Discover crate
    /// computes it; empty when the writer supplied none.
    pub input_digest: String,
    /// The input revisions the generation was activated at
    /// (`TasteInputFence::encode`); empty until activation.
    pub input_fence: String,
    /// The generation this write was staged to replace, empty when the
    /// subject had none; activation refuses once the pointer names another.
    pub base_generation: String,
    /// The taste profile as JSON (`bookclerk_discover::SemanticProfile`)
    /// when it fits one piece; empty when the taste has none or it is in
    /// [`Self::profile_parts`] pieces.
    pub profile_json: String,
    /// How many `discover_taste_parts` pieces hold the profile, numbered
    /// from 0, when it was too wide for one piece.
    pub profile_parts: Option<i64>,
    /// Unix milliseconds when this write began; a write never activated
    /// is abandoned once this is old enough.
    pub started_ms: i64,
    /// Unix milliseconds when a newer generation replaced this one; it is
    /// deleted once a reader can no longer be part way through it.
    pub retired_ms: Option<i64>,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
