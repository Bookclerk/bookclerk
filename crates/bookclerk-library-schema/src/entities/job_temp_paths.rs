//! SeaORM entity for scratch directories associated with a durable job or
//! with the upload of a branch's offered copy.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "job_temp_paths")]
pub struct Model {
    /// Surrogate primary key assigned by the database.
    #[sea_orm(primary_key)]
    pub id: i64,
    /// Owner: a job (`jobs.id`), or the upload of a branch's offered copy
    /// (`node_upload_sessions.upload_id`). Not a foreign key; the scratch
    /// sweep drops the rows of owners that are gone.
    pub job_id: String,
    /// Absolute filesystem path of a scratch directory or file.
    pub path: String,
    /// RFC 3339 timestamp when the path was registered.
    pub created_at: String,
    /// Bytes reserved against `jobs.temp_quota_bytes` for this path.
    pub reserved_bytes: i64,
}

/// Declared SeaORM relations (none: `job_id` names a job or an upload).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
