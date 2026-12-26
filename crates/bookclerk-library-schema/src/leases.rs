//! Named library leases on a bare connection.
//!
//! The `library_leases` rows, their fencing compare-and-swap writes and the
//! lease names. Schema migration takes [`MIGRATION_LEASE`] before any store
//! exists, so the connection-level half lives here; the store wrappers,
//! fences and singleton duties stay in the library's `store_support::leases`,
//! which documents the lease model.

use std::time::Duration;

use chrono::Utc;
use sea_orm::sea_query::Expr;
use sea_orm::{ActiveValue::Set, ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter};

use crate::entities::library_leases;
use crate::error::{LibraryError, Result};

/// Lease of the job retention duty (terminal `jobs` rows).
pub const JOB_RETENTION_LEASE: &str = "maintenance.jobs";
/// Lease of the event retention duty (terminal deliveries, empty events,
/// stale subscriber catalog rows).
pub const EVENT_RETENTION_LEASE: &str = "maintenance.events";
/// Lease of the plugin KV expiry duty.
pub const KV_EXPIRY_LEASE: &str = "maintenance.kv";
/// Lease of the session duty (expired operator sessions, OIDC RP states,
/// WebAuthn challenges).
pub const SESSION_EXPIRY_LEASE: &str = "maintenance.sessions";
/// Lease of the record retention duty (expired credentials and tokens,
/// finished uploads, abandoned scan inventories, old audit rows).
pub const RECORD_RETENTION_LEASE: &str = "maintenance.records";
/// Lease of the entity duty (people, series and books held in several rows).
pub const ENTITY_RECONCILE_LEASE: &str = "maintenance.entities";
/// Lease a schema migration runs under (see
/// [`crate::apply_host_schema_with_batch_opts`]).
pub const MIGRATION_LEASE: &str = "schema.migrate";

/// A held library lease.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryLease {
    /// Lease name.
    pub name: String,
    /// Holder (a node id).
    pub holder: String,
    /// Fencing token; a new holder always gets a larger one.
    pub token: i64,
    /// Expiry in Unix milliseconds.
    pub expires_at_ms: i64,
}

impl LibraryLease {
    /// True when the lease has not expired at `now_ms`.
    #[must_use]
    pub fn is_held_at(&self, now_ms: i64) -> bool {
        self.expires_at_ms > now_ms
    }
}

/// Unix milliseconds `ttl` from now.
fn expiry_after(ttl: Duration) -> i64 {
    Utc::now()
        .timestamp_millis()
        .saturating_add(i64::try_from(ttl.as_millis()).unwrap_or(i64::MAX))
}

/// `acquire_lease` on a bare connection (schema migration runs before a
/// `LibraryStore` exists).
///
/// # Errors
///
/// Returns an error when the read or write fails.
pub async fn acquire_lease_on<C: ConnectionTrait>(
    db: &C,
    name: &str,
    holder: &str,
    ttl: Duration,
) -> Result<Option<LibraryLease>> {
    let now_ms = Utc::now().timestamp_millis();
    let expires_at_ms = expiry_after(ttl);
    let renewed_at = Utc::now().to_rfc3339();
    let lease = |token| LibraryLease {
        name: name.to_string(),
        holder: holder.to_string(),
        token,
        expires_at_ms,
    };
    let Some(row) = library_leases::Entity::find_by_id(name.to_string())
        .one(db)
        .await
        .map_err(LibraryError::Orm)?
    else {
        let model = library_leases::ActiveModel {
            name: Set(name.to_string()),
            holder: Set(holder.to_string()),
            token: Set(1),
            expires_at_ms: Set(expires_at_ms),
            renewed_at: Set(renewed_at),
        };
        return match library_leases::Entity::insert(model).exec(db).await {
            Ok(_) => Ok(Some(lease(1))),
            // A concurrent first acquire inserted the row; this one lost.
            Err(err) => match load_lease_on(db, name).await? {
                Some(_) => Ok(None),
                None => Err(LibraryError::Orm(err)),
            },
        };
    };
    // Every expired row is a takeover, even by the same holder string: two
    // processes can share a holder id (a node id), and the stalled one must
    // not pass a fence check with the token its replacement now holds.
    let token = if row.expires_at_ms <= now_ms {
        row.token + 1
    } else if row.holder == holder {
        row.token
    } else {
        return Ok(None);
    };
    let res = library_leases::Entity::update_many()
        .col_expr(
            library_leases::Column::Holder,
            Expr::value(holder.to_string()),
        )
        .col_expr(library_leases::Column::Token, Expr::value(token))
        .col_expr(
            library_leases::Column::ExpiresAtMs,
            Expr::value(expires_at_ms),
        )
        .col_expr(library_leases::Column::RenewedAt, Expr::value(renewed_at))
        .filter(library_leases::Column::Name.eq(name))
        .filter(library_leases::Column::Holder.eq(row.holder))
        .filter(library_leases::Column::Token.eq(row.token))
        .exec(db)
        .await
        .map_err(LibraryError::Orm)?;
    Ok((res.rows_affected == 1).then(|| lease(token)))
}

/// `renew_lease` on a bare connection.
///
/// # Errors
///
/// Returns an error when the write fails.
pub async fn renew_lease_on<C: ConnectionTrait>(
    db: &C,
    lease: &LibraryLease,
    ttl: Duration,
) -> Result<Option<LibraryLease>> {
    let now_ms = Utc::now().timestamp_millis();
    let expires_at_ms = expiry_after(ttl);
    let res = library_leases::Entity::update_many()
        .col_expr(
            library_leases::Column::ExpiresAtMs,
            Expr::value(expires_at_ms),
        )
        .col_expr(
            library_leases::Column::RenewedAt,
            Expr::value(Utc::now().to_rfc3339()),
        )
        .filter(library_leases::Column::Name.eq(lease.name.as_str()))
        .filter(library_leases::Column::Holder.eq(lease.holder.as_str()))
        .filter(library_leases::Column::Token.eq(lease.token))
        .filter(library_leases::Column::ExpiresAtMs.gt(now_ms))
        .exec(db)
        .await
        .map_err(LibraryError::Orm)?;
    Ok((res.rows_affected == 1).then(|| LibraryLease {
        expires_at_ms,
        ..lease.clone()
    }))
}

/// `release_lease` on a bare connection.
///
/// # Errors
///
/// Returns an error when the write fails.
pub async fn release_lease_on<C: ConnectionTrait>(db: &C, lease: &LibraryLease) -> Result<()> {
    library_leases::Entity::update_many()
        .col_expr(library_leases::Column::ExpiresAtMs, Expr::value(0_i64))
        .filter(library_leases::Column::Name.eq(lease.name.as_str()))
        .filter(library_leases::Column::Holder.eq(lease.holder.as_str()))
        .filter(library_leases::Column::Token.eq(lease.token))
        .exec(db)
        .await
        .map_err(LibraryError::Orm)?;
    Ok(())
}

/// `load_lease` on a bare connection.
///
/// # Errors
///
/// Returns an error when the read fails.
pub async fn load_lease_on<C: ConnectionTrait>(db: &C, name: &str) -> Result<Option<LibraryLease>> {
    Ok(library_leases::Entity::find_by_id(name.to_string())
        .one(db)
        .await
        .map_err(LibraryError::Orm)?
        .map(lease_from_row))
}

/// Maps a `library_leases` row to a [`LibraryLease`].
#[doc(hidden)]
pub fn lease_from_row(row: library_leases::Model) -> LibraryLease {
    LibraryLease {
        name: row.name,
        holder: row.holder,
        token: row.token,
        expires_at_ms: row.expires_at_ms,
    }
}
