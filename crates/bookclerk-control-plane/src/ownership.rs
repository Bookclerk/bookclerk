//! Node ownership: which user may administer a node.
//!
//! An operator assigns a node to a user (`nodes.owner_user_id`), or the
//! user enrolls a branch node of their own (see `enrollment`). That user
//! may then change the node's `node.runtime` document (budgets, drain,
//! display name) without operator authority, through a
//! [`ConfigActor::NodeOwner`] that only [`verify_node_owner`] builds.
//! Placement labels, deployments, and every other document stay operator
//! writes.

use crate::EntityKind;
use sea_orm::sea_query::Expr;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

use super::documents::{ConfigActor, VerifiedNodeOwner};
use super::identity::{list_nodes, load_node, NodeKind, NodeRecord};
use crate::entities::nodes;
use crate::error::{LibraryError, Result};
use crate::models::UserStatus;
use crate::store::LibraryStore;

/// Error for a node the user does not own. An unknown node reads the same,
/// so a non-owner cannot probe which node ids exist.
fn not_owned(node_id: &str) -> LibraryError {
    LibraryError::Forbidden(format!("node {node_id} is not owned by this user"))
}

/// Returns a [`ConfigActor::NodeOwner`] for `user_id` on `node_id` when the
/// node's stored owner is that user.
///
/// # Errors
///
/// Returns [`LibraryError::Forbidden`] when the node is unknown or owned by
/// someone else, and the read error when the lookup fails.
pub async fn verify_node_owner(
    store: &LibraryStore,
    user_id: i64,
    node_id: &str,
) -> Result<ConfigActor> {
    let node = match load_node(store, node_id).await {
        Ok(node) => node,
        Err(LibraryError::NotFound(_)) => return Err(not_owned(node_id)),
        Err(err) => return Err(err),
    };
    if node.owner_user_id != Some(user_id) {
        return Err(not_owned(node_id));
    }
    Ok(ConfigActor::NodeOwner(
        VerifiedNodeOwner::after_owner_check(
            user_id,
            node.node_id,
            format!("node-owner:{user_id}"),
        ),
    ))
}

/// Assigns `node_id` to `owner` (a user id), or clears its owner.
///
/// The owner must be an active user. Any role may own a node: owning one
/// lets the user administer it, while the work the node is trusted with
/// still follows the user's role. Assigning a branch to an Owner or
/// Administrator confirms it for them ([`confirm_branch`]).
///
/// # Errors
///
/// Returns [`LibraryError::Forbidden`] unless the actor is an operator,
/// [`LibraryError::NotFound`] when the node or user is unknown,
/// [`LibraryError::Invalid`] when the user is disabled, and the write error
/// when the update fails.
pub async fn set_node_owner(
    store: &LibraryStore,
    actor: &ConfigActor,
    node_id: &str,
    owner: Option<i64>,
) -> Result<NodeRecord> {
    if !matches!(actor, ConfigActor::Operator { .. }) {
        return Err(LibraryError::Forbidden(
            "unauthorized configuration write: operator authority is required".into(),
        ));
    }
    let mut confirmed = false;
    if let Some(user_id) = owner {
        let user = store
            .get_user(user_id)
            .await?
            .ok_or_else(|| LibraryError::not_found(EntityKind::User, user_id))?;
        if user.status != UserStatus::Active {
            return Err(LibraryError::Invalid(format!(
                "user {user_id} is disabled and cannot own a node"
            )));
        }
        confirmed = user.role.is_privileged();
    }
    let res = nodes::Entity::update_many()
        .col_expr(nodes::Column::OwnerUserId, Expr::value(owner))
        .col_expr(
            nodes::Column::OwnerConfirmed,
            Expr::value(i64::from(confirmed)),
        )
        .filter(nodes::Column::NodeId.eq(node_id))
        .exec(store.db())
        .await
        .map_err(LibraryError::Orm)?;
    if res.rows_affected == 0 {
        return Err(LibraryError::not_found(EntityKind::Node, node_id));
    }
    load_node(store, node_id).await
}

/// Confirms branch `node_id` for its owner, an Owner or Administrator, so it
/// may run every patron's work instead of only theirs.
///
/// A branch that joined while its owner was a Member keeps a Member's trust
/// after they are promoted until this is called. The caller has checked
/// who asks: the operator, or `by` with a fresh second factor.
///
/// # Arguments
///
/// * `node_id` - The branch.
/// * `by` - The signed-in user who confirms, who must own the branch; `None`
///   for the operator.
///
/// # Errors
///
/// Returns [`LibraryError::Forbidden`] when `by` does not own the node (an
/// unknown node reads the same), [`LibraryError::NotFound`] when the
/// operator names an unknown node, [`LibraryError::Invalid`] when the node
/// is not a branch of an active Owner or Administrator, and the read or
/// write error.
pub async fn confirm_branch(
    store: &LibraryStore,
    node_id: &str,
    by: Option<i64>,
) -> Result<NodeRecord> {
    if let Some(user_id) = by {
        verify_node_owner(store, user_id, node_id).await?;
    }
    let node = load_node(store, node_id).await?;
    let owner = match node.owner_user_id {
        Some(owner) if node.kind == NodeKind::Branch => store.get_user(owner).await?,
        _ => None,
    };
    let Some(owner) =
        owner.filter(|user| user.status == UserStatus::Active && user.role.is_privileged())
    else {
        return Err(LibraryError::Invalid(format!(
            "node {node_id} is not a branch of an active Owner or Administrator"
        )));
    };
    // Guarded on the owner just checked, so a reassignment meanwhile is not
    // confirmed for someone else.
    let updated = nodes::Entity::update_many()
        .col_expr(nodes::Column::OwnerConfirmed, Expr::value(1_i64))
        .filter(nodes::Column::NodeId.eq(node_id))
        .filter(nodes::Column::OwnerUserId.eq(owner.id))
        .exec(store.db())
        .await
        .map_err(LibraryError::Orm)?;
    if updated.rows_affected == 0 {
        return Err(not_owned(node_id));
    }
    load_node(store, node_id).await
}

/// Nodes `user_id` owns, sorted by id.
///
/// # Errors
///
/// Returns an error when the read fails.
pub async fn nodes_owned_by(store: &LibraryStore, user_id: i64) -> Result<Vec<NodeRecord>> {
    Ok(list_nodes(store)
        .await?
        .into_iter()
        .filter(|node| node.owner_user_id == Some(user_id))
        .collect())
}
