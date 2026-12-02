//! SeaORM entity for `taste_work_row_parts`: the later pieces of a
//! `taste_work_rows` title too wide for one piece the database plugin
//! carries.
//!
//! Written after the work's `taste_work_rows` row and fenced by its
//! `refreshed_at`, so only the refresh that wrote the row adds pieces to
//! it. A reader joins the pieces in `seq` order after the row's own and
//! checks the row's digest.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "taste_work_row_parts")]
pub struct Model {
    /// The work (`works.id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub work_id: String,
    /// The piece's place in the title, from 1 (the row holds piece 0).
    #[sea_orm(primary_key, auto_increment = false)]
    pub seq: i64,
    /// The piece.
    pub body: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
