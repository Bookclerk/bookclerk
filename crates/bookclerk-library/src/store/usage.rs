//! The units a metadata provider spent on each account per UTC day
//! (`account_usage`), against the daily budget its `[metadata]` table
//! declares.
//!
//! A charge is one atomic host batch through the canonical SQL-v1
//! contract: prune the account's past days, insert today's row when it is
//! missing (`INSERT OR IGNORE`, since SQL-v1 has no `ON CONFLICT … DO
//! UPDATE`), then add the units only while the sum stays within the limit.
//! The guard sits in the `UPDATE`'s `WHERE`, so two nodes charging one
//! account at once can never spend more than the limit between them. Rows
//! are written only while the account row exists (its foreign key), so a
//! charge for an account that was never recorded charges nothing.

use chrono::{DateTime, NaiveDate, Utc};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

use super::LibraryStore;
use crate::control_plane::batch;
use crate::entities::{account_links, account_usage, portal_identities, users};
use crate::error::{LibraryError, Result};
use crate::models::UserRole;

/// `WHERE` guard that keeps a write to rows of an account that exists.
const ACCOUNT_EXISTS: &str =
    " AND EXISTS (SELECT 1 FROM accounts WHERE plugin_key = ? AND account_id = ?)";

/// The UTC day `at` falls on, as the `day` column stores it.
#[must_use]
pub fn usage_day(at: DateTime<Utc>) -> String {
    at.date_naive().format("%Y-%m-%d").to_string()
}

/// When the UTC day after `at` begins: the moment a spent daily budget is
/// whole again.
#[must_use]
pub fn next_usage_day(at: DateTime<Utc>) -> DateTime<Utc> {
    at.date_naive()
        .succ_opt()
        .unwrap_or(NaiveDate::MAX)
        .and_hms_opt(0, 0, 0)
        .map_or(at, |midnight| midnight.and_utc())
}

/// A value that fits the database's signed 64-bit integers.
fn units(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

impl LibraryStore {
    /// Charges `cost` units to one account's day, unless that would take the
    /// day past `limit`.
    ///
    /// A zero `cost` always fits and writes nothing.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - The account's plugin.
    /// * `account_id` - The account.
    /// * `at` - When the call is made (its UTC day is charged).
    /// * `cost` - Units the call costs.
    /// * `limit` - Most units the day may hold.
    ///
    /// # Returns
    ///
    /// True when the units were charged; false when the day's budget does
    /// not have them, or no account row exists.
    ///
    /// # Errors
    ///
    /// Returns an error when the batch fails.
    pub async fn charge_account_units(
        &self,
        plugin_key: &str,
        account_id: &str,
        at: DateTime<Utc>,
        cost: u64,
        limit: u64,
    ) -> Result<bool> {
        if cost == 0 {
            return Ok(true);
        }
        if cost > limit {
            return Ok(false);
        }
        let day = usage_day(at);
        let now = super::now_str();
        let operation_id = format!("account-usage-{}", uuid::Uuid::new_v4());
        let reply = self
            .execute_host_batch(batch::request(
                &operation_id,
                vec![
                    batch::exec(
                        "DELETE FROM account_usage WHERE plugin_key = ? AND account_id = ? \
                         AND day < ?",
                        vec![
                            batch::text(plugin_key),
                            batch::text(account_id),
                            batch::text(&day),
                        ],
                    ),
                    batch::exec(
                        &format!(
                            "INSERT OR IGNORE INTO account_usage \
                             (plugin_key, account_id, day, units, updated_at) \
                             SELECT ?, ?, ?, 0, ? WHERE 1 = 1{ACCOUNT_EXISTS}"
                        ),
                        vec![
                            batch::text(plugin_key),
                            batch::text(account_id),
                            batch::text(&day),
                            batch::text(&now),
                            batch::text(plugin_key),
                            batch::text(account_id),
                        ],
                    ),
                    batch::exec(
                        "UPDATE account_usage SET units = units + ?, updated_at = ? \
                         WHERE plugin_key = ? AND account_id = ? AND day = ? \
                         AND units <= ?",
                        vec![
                            batch::int(units(cost)),
                            batch::text(&now),
                            batch::text(plugin_key),
                            batch::text(account_id),
                            batch::text(&day),
                            batch::int(units(limit - cost)),
                        ],
                    ),
                ],
            ))
            .await?;
        Ok(batch::rows_affected(&reply, 2) == 1)
    }

    /// Units charged to one account on the UTC day of `at`.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn account_units_used(
        &self,
        plugin_key: &str,
        account_id: &str,
        at: DateTime<Utc>,
    ) -> Result<u64> {
        let row = account_usage::Entity::find()
            .filter(account_usage::Column::PluginKey.eq(plugin_key))
            .filter(account_usage::Column::AccountId.eq(account_id))
            .filter(account_usage::Column::Day.eq(usage_day(at)))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(row.map_or(0, |row| u64::try_from(row.units).unwrap_or(0)))
    }
}

impl LibraryStore {
    /// Whether one of a plugin's accounts may serve the library's lookups
    /// (a metadata provider's lookup account): it is linked to no person
    /// (an operator connected it), or to an owner or administrator. An
    /// account only members linked is theirs, so its allowance is never
    /// spent on the library's lookups.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - The account's plugin.
    /// * `account_id` - The account.
    ///
    /// # Errors
    ///
    /// Returns an error when the library cannot be read.
    pub async fn account_serves_lookups(&self, plugin_key: &str, account_id: &str) -> Result<bool> {
        let links = super::keyset::read_keyset(
            self,
            account_links::Entity::find()
                .filter(account_links::Column::PluginKey.eq(plugin_key))
                .filter(account_links::Column::AccountId.eq(account_id)),
            &[account_links::Column::Id],
        )
        .await?;
        if links.is_empty() {
            return Ok(true);
        }
        for link in links {
            let Some(identity) = portal_identities::Entity::find_by_id(link.identity_id)
                .one(&self.db)
                .await
                .map_err(LibraryError::Orm)?
            else {
                continue;
            };
            let Some(user_id) = identity.user_id else {
                continue;
            };
            let Some(user) = users::Entity::find_by_id(user_id)
                .one(&self.db)
                .await
                .map_err(LibraryError::Orm)?
            else {
                continue;
            };
            match UserRole::parse(&user.role) {
                Some(UserRole::Owner | UserRole::Administrator) => return Ok(true),
                Some(UserRole::Member) | None => {}
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, TimeZone, Utc};

    use super::{next_usage_day, usage_day};
    use crate::models::UserRole;
    use crate::test_support::{sqlite, Profile};

    const KEY: &str = "plugin:hardcover";

    fn at(day: u32, hour: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, day, hour, 0, 0)
            .single()
            .expect("in range")
    }

    #[test]
    fn a_day_runs_from_utc_midnight_to_utc_midnight() {
        let late = Utc
            .with_ymd_and_hms(2026, 12, 31, 23, 59, 59)
            .single()
            .expect("in range");
        assert_eq!(usage_day(late), "2026-12-31");
        assert_eq!(
            next_usage_day(late),
            Utc.with_ymd_and_hms(2027, 1, 1, 0, 0, 0)
                .single()
                .expect("in range")
        );
    }

    /// Charges add up to the limit and no further, a new day starts empty
    /// and prunes the old one, and an unknown account is never charged.
    #[tokio::test]
    async fn charges_stop_at_the_daily_limit_and_reset_each_utc_day() {
        for profile in Profile::ALL {
            let store = sqlite::memory(profile).await.into_store();
            store
                .upsert_account(KEY, "reader", "", None, false, "hardcover")
                .await
                .unwrap();
            let charge = |when, cost| store.charge_account_units(KEY, "reader", when, cost, 5);
            assert!(charge(at(15, 9), 2).await.unwrap(), "{profile:?}");
            assert!(charge(at(15, 10), 3).await.unwrap(), "{profile:?}");
            assert!(!charge(at(15, 11), 1).await.unwrap(), "{profile:?}");
            assert!(charge(at(15, 11), 0).await.unwrap(), "{profile:?}");
            assert!(!charge(at(15, 11), 6).await.unwrap(), "{profile:?}");
            assert_eq!(
                store
                    .account_units_used(KEY, "reader", at(15, 12))
                    .await
                    .unwrap(),
                5
            );

            assert!(charge(at(16, 0), 4).await.unwrap(), "{profile:?}");
            assert_eq!(
                store
                    .account_units_used(KEY, "reader", at(16, 1))
                    .await
                    .unwrap(),
                4
            );
            assert_eq!(
                store
                    .account_units_used(KEY, "reader", at(15, 12))
                    .await
                    .unwrap(),
                0,
                "the past day is pruned"
            );

            assert!(!store
                .charge_account_units(KEY, "nobody", at(16, 1), 1, 5)
                .await
                .unwrap());
        }
    }

    /// An account nobody linked, or one an owner or administrator linked,
    /// serves lookups; one only members linked does not.
    #[tokio::test]
    async fn only_unlinked_or_administrator_accounts_serve_lookups() {
        for profile in Profile::ALL {
            let store = sqlite::memory(profile).await.into_store();
            for account in ["operator", "admin", "member"] {
                store
                    .upsert_account(KEY, account, "", None, false, "hardcover")
                    .await
                    .unwrap();
            }
            let link = |role, account: &'static str| {
                let store = store.clone();
                async move {
                    let user = store.create_user(role, Some(account), None).await.unwrap();
                    let identity = store
                        .ensure_local_portal_identity(user.id, Some(account))
                        .await
                        .unwrap();
                    store
                        .link_account(identity.id, KEY, account, "hardcover")
                        .await
                        .unwrap();
                }
            };
            link(UserRole::Administrator, "admin").await;
            link(UserRole::Member, "member").await;
            let serves = |account| store.account_serves_lookups(KEY, account);
            assert!(serves("operator").await.unwrap(), "{profile:?}");
            assert!(serves("admin").await.unwrap(), "{profile:?}");
            assert!(!serves("member").await.unwrap(), "{profile:?}");
        }
    }
}
