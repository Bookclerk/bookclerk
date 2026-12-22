//! SeaORM entity for `node_upload_sessions`: one title's streamed upload
//! from a branch node to a shared node (H-4 design, section 6). Written by
//! `control_plane::uploads`.

use sea_orm::entity::prelude::*;

/// Row shape for one upload.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "node_upload_sessions")]
pub struct Model {
    /// Upload id (hyphenated UUID).
    #[sea_orm(primary_key, auto_increment = false)]
    pub upload_id: String,
    /// `hash_token` of the bearer token; the token itself is never stored.
    pub token_hash: String,
    /// Branch node the upload was granted to.
    pub node_id: String,
    /// Acquire job the upload belongs to.
    pub job_id: String,
    /// Lease generation the grant was made under; the upload is accepted
    /// only while it is the job's live fence for this node.
    pub lease_generation: i64,
    /// Shared node that keeps the offered files aside for its acquire.
    pub receiving_node_id: String,
    /// The title's holding (`holdings.id`): the account holding of a job's
    /// copy offer, or the node holding of a branch's catalog offer.
    pub holding_id: String,
    /// Empty: an offer names no storage key (the column predates offers,
    /// when an upload's primary audio key was kept here).
    pub primary_key: String,
    /// The offer (JSON object `{offer, catalogDigest?}`): every offered
    /// file, and for a catalog offer the title's manifest digest at grant.
    pub manifest_json: String,
    /// Indexes of the offered files received whole (JSON list).
    pub received_json: String,
    /// `open`, `committed` or `aborted`.
    pub state: String,
    /// RFC 3339 grant time.
    pub created_at: String,
    /// RFC 3339 time after which the token is refused.
    pub expires_at: String,
    /// RFC 3339 commit time.
    pub committed_at: Option<String>,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
