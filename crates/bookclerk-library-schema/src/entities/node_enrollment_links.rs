//! SeaORM entity for `node_enrollment_links`: single-use links that enroll a
//! branch node into this library. Only the public key each link's secret derives is stored.

use sea_orm::entity::prelude::*;

/// Row shape for one enrollment link.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "node_enrollment_links")]
pub struct Model {
    /// Public link id (the second field of `bcn1.<link_id>.<secret>.<library_key>`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub link_id: String,
    /// The Ed25519 public key the link's secret derives (base64url without
    /// padding). The secret itself is never stored, and an invite's never
    /// sent.
    pub invite_key: String,
    /// User who will own the enrolled node.
    pub for_user_id: i64,
    /// Free-form label shown in listings.
    pub label: String,
    /// Audit id of the minter (`operator:<id>` or `user:<id>`).
    pub created_by: String,
    /// RFC 3339 mint time.
    pub created_at: String,
    /// RFC 3339 expiry.
    pub expires_at: String,
    /// RFC 3339 redeem time, once redeemed.
    pub redeemed_at: Option<String>,
    /// Node the redeem created.
    pub redeemed_node_id: Option<String>,
    /// RFC 3339 revoke time, once revoked.
    pub revoked_at: Option<String>,
    /// `1` when the user who approved a branch sign-in chose "Bring my
    /// store connections to this branch": the redeem answer then carries
    /// the user's own shareable store accounts, sealed to the node.
    pub bring_accounts: i64,
    /// `1` when making the link was confirmed with a second factor or done
    /// by the operator; the node it enrolls keeps it
    /// (`nodes.owner_confirmed`).
    pub owner_confirmed: i64,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
