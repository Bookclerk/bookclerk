//! An account owner's permission for the outside services a storefront
//! plugin asks for (`docs/server/stores.md#outside-services`).
//!
//! What a service gets may be signed with the account's sign-in, so a plugin
//! sends it nothing until the account's owner allows it. The question is
//! asked the first time a download needs the service: the host records it
//! here, and the owner answers it on the Accounts page. An answer covers the
//! permission and the service it was asked about and no other, and counts
//! only while whoever gave it is linked to the account: however the account
//! changes hands, its next owner is asked again.

use bookclerk_plugin_abi::{AccountPermission, PermissionKey};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder};

use super::{now_str, LibraryStore};
use crate::entities::{account_links, account_permissions};
use crate::error::{LibraryError, Result};
use crate::store_support::{batch, bump, LiveTopic};

/// What an account's owner said about an outside service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionAnswer {
    /// A download needed the service and the account's current owner has not
    /// answered yet.
    Asked,
    /// The owner allows it.
    Allowed,
    /// The owner refused it.
    Refused,
}

impl PermissionAnswer {
    /// The answer's name in the web API.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Asked => "asked",
            Self::Allowed => "allowed",
            Self::Refused => "refused",
        }
    }
}

/// Names one question about one service. An answer carries the id its owner
/// was shown, so it never covers a service that took its place since.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionQuestionId(String);

impl PermissionQuestionId {
    /// The id a client sent back. Any text is accepted: one that names no
    /// question answers nothing.
    #[must_use]
    pub fn from_client(id: String) -> Self {
        Self(id)
    }

    /// The id as text, for the web API.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A question put to one account's owner, and their answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionQuestion {
    /// Which question this is.
    pub id: PermissionQuestionId,
    /// The permission and the service the owner was asked about.
    pub about: AccountPermission,
    /// What they answered.
    pub answer: PermissionAnswer,
}

impl LibraryStore {
    /// The questions downloads from an account have asked its owner, by
    /// permission key.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn account_permissions(
        &self,
        plugin_key: &str,
        account_id: &str,
    ) -> Result<Vec<PermissionQuestion>> {
        let rows = account_permissions::Entity::find()
            .filter(account_permissions::Column::PluginKey.eq(plugin_key))
            .filter(account_permissions::Column::AccountId.eq(account_id))
            .order_by_asc(account_permissions::Column::Permission)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        let owners: Vec<i64> = account_links::Entity::find()
            .filter(account_links::Column::PluginKey.eq(plugin_key))
            .filter(account_links::Column::AccountId.eq(account_id))
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .map(|link| link.identity_id)
            .collect();
        Ok(rows
            .into_iter()
            .filter_map(|row| {
                let owner_answered = row.answered_by.is_some_and(|id| owners.contains(&id));
                let answer = match row.allowed {
                    Some(1) if owner_answered => PermissionAnswer::Allowed,
                    Some(_) if owner_answered => PermissionAnswer::Refused,
                    _ => PermissionAnswer::Asked,
                };
                Some(PermissionQuestion {
                    id: PermissionQuestionId(row.question),
                    about: AccountPermission::parse(&row.permission, &row.service)?,
                    answer,
                })
            })
            .collect())
    }

    /// The permissions the account's owner allows now, by permission key.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn allowed_account_permissions(
        &self,
        plugin_key: &str,
        account_id: &str,
    ) -> Result<Vec<AccountPermission>> {
        Ok(self
            .account_permissions(plugin_key, account_id)
            .await?
            .into_iter()
            .filter(|question| question.answer == PermissionAnswer::Allowed)
            .map(|question| question.about)
            .collect())
    }

    /// Asks the account's owner about a service, because a download needed
    /// it. An answer they already gave about the same permission and service
    /// stands; one about another service is dropped and asked again.
    ///
    /// The caller checks that the plugin declares the permission.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError`] when the write fails.
    pub async fn ask_account_permission(
        &self,
        plugin_key: &str,
        account_id: &str,
        needed: &AccountPermission,
    ) -> Result<()> {
        let now = now_str();
        let permission = needed.permission.as_str();
        let service = needed.service.as_str();
        let question = uuid::Uuid::new_v4().to_string();
        self.execute_host_batch(batch::request(
            &format!("account-permission-ask-{}", uuid::Uuid::new_v4()),
            vec![
                batch::exec(
                    "UPDATE account_permissions SET service = ?, question = ?, \
                     allowed = NULL, answered_by = NULL, updated_at = ? \
                     WHERE plugin_key = ? AND account_id = ? AND permission = ? \
                     AND service <> ?",
                    vec![
                        batch::text(service),
                        batch::text(&question),
                        batch::text(&now),
                        batch::text(plugin_key),
                        batch::text(account_id),
                        batch::text(permission),
                        batch::text(service),
                    ],
                ),
                batch::exec(
                    "INSERT OR IGNORE INTO account_permissions \
                     (plugin_key, account_id, permission, service, question, allowed, \
                      updated_at) \
                     SELECT ?, ?, ?, ?, ?, NULL, ? WHERE 1 = 1 AND EXISTS \
                     (SELECT 1 FROM accounts WHERE plugin_key = ? AND account_id = ?)",
                    vec![
                        batch::text(plugin_key),
                        batch::text(account_id),
                        batch::text(permission),
                        batch::text(service),
                        batch::text(&question),
                        batch::text(&now),
                        batch::text(plugin_key),
                        batch::text(account_id),
                    ],
                ),
                // An open Accounts page shows the question at once.
                bump(LiveTopic::Accounts),
            ],
        ))
        .await?;
        Ok(())
    }

    /// Forgets an account's questions and their answers, because the account
    /// is revoked.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the write fails.
    pub(crate) async fn forget_account_permissions(
        &self,
        plugin_key: &str,
        account_id: &str,
    ) -> Result<()> {
        account_permissions::Entity::delete_many()
            .filter(account_permissions::Column::PluginKey.eq(plugin_key))
            .filter(account_permissions::Column::AccountId.eq(account_id))
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(())
    }

    /// Records the owner's answer to a question they were asked.
    ///
    /// The write is guarded on `identity_id` still being linked to the
    /// account, so only its owner answers.
    ///
    /// # Arguments
    ///
    /// * `identity_id` - The portal identity that answers.
    /// * `plugin_key` - The account's plugin.
    /// * `account_id` - The account.
    /// * `permission` - The permission the question is about.
    /// * `question` - The question the owner was shown.
    /// * `allowed` - Whether the plugin may use the service.
    ///
    /// # Returns
    ///
    /// `false` when `question` is not the permission's current one, or the
    /// account is not this identity's.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError`] when the write fails.
    pub async fn answer_account_permission(
        &self,
        identity_id: i64,
        plugin_key: &str,
        account_id: &str,
        permission: &PermissionKey,
        question: &PermissionQuestionId,
        allowed: bool,
    ) -> Result<bool> {
        let reply = self
            .execute_host_batch(batch::request(
                &format!("account-permission-answer-{}", uuid::Uuid::new_v4()),
                vec![
                    batch::exec(
                        "UPDATE account_permissions SET allowed = ?, answered_by = ?, \
                         updated_at = ? \
                         WHERE plugin_key = ? AND account_id = ? AND permission = ? \
                         AND question = ? AND EXISTS \
                         (SELECT 1 FROM account_links WHERE identity_id = ? \
                          AND plugin_key = ? AND account_id = ?)",
                        vec![
                            batch::int(i64::from(allowed)),
                            batch::int(identity_id),
                            batch::text(&now_str()),
                            batch::text(plugin_key),
                            batch::text(account_id),
                            batch::text(permission.as_str()),
                            batch::text(question.as_str()),
                            batch::int(identity_id),
                            batch::text(plugin_key),
                            batch::text(account_id),
                        ],
                    ),
                    bump(LiveTopic::Accounts),
                ],
            ))
            .await?;
        Ok(batch::rows_affected(&reply, 0) > 0)
    }
}

#[cfg(test)]
mod tests {
    use bookclerk_plugin_abi::AccountPermission;
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

    use super::{account_links, LibraryStore, PermissionAnswer, PermissionQuestion};
    use crate::store_support::LiveTopic;
    use crate::test_support::{sqlite, Profile};

    const KEY: &str = "plugin:echo";

    /// The permission `key` for `service`.
    fn wants(key: &str, service: &str) -> AccountPermission {
        AccountPermission::parse(key, service).unwrap()
    }

    /// The only question account `a1` is asked now.
    async fn question(store: &LibraryStore) -> PermissionQuestion {
        let mut all = store.account_permissions(KEY, "a1").await.unwrap();
        assert_eq!(all.len(), 1);
        all.remove(0)
    }

    /// Answers `asked` for account `a1` as `person`.
    async fn answer(
        store: &LibraryStore,
        person: i64,
        asked: &PermissionQuestion,
        allowed: bool,
    ) -> bool {
        store
            .answer_account_permission(
                person,
                KEY,
                "a1",
                &asked.about.permission,
                &asked.id,
                allowed,
            )
            .await
            .unwrap()
    }

    /// What account `a1`'s owner allows now.
    async fn allowed(store: &LibraryStore) -> Vec<AccountPermission> {
        store.allowed_account_permissions(KEY, "a1").await.unwrap()
    }

    /// Nothing is allowed until the owner says so, and an answer covers the
    /// service it was asked about only.
    #[tokio::test]
    async fn an_answer_covers_its_own_service_and_stands_until_that_changes() {
        let first = wants("device", "one.example");
        let second = wants("device", "two.example");
        for profile in Profile::ALL {
            let store = sqlite::memory(profile).await.into_store();
            store
                .upsert_account(KEY, "a1", "us", None, true, "echo")
                .await
                .unwrap();
            let owner = store
                .upsert_portal_identity("test", "owner", None)
                .await
                .unwrap();
            assert!(allowed(&store).await.is_empty());
            let before = store.topic_counter(LiveTopic::Accounts).await.unwrap();
            store
                .ask_account_permission(KEY, "a1", &first)
                .await
                .unwrap();
            let after = store.topic_counter(LiveTopic::Accounts).await.unwrap();
            assert_ne!(before, after, "an open Accounts page hears of it");
            assert!(allowed(&store).await.is_empty(), "asked is not allowed");
            let asked = question(&store).await;
            assert_eq!(asked.answer, PermissionAnswer::Asked);
            assert_eq!(asked.about, first);
            // Someone the account is not linked to answers nothing.
            assert!(!answer(&store, owner.id, &asked, true).await);
            store
                .link_account(owner.id, KEY, "a1", "echo")
                .await
                .unwrap();
            assert!(answer(&store, owner.id, &asked, true).await);
            assert_eq!(allowed(&store).await, std::slice::from_ref(&first));

            // The same question again keeps the answer; another drops it.
            store
                .ask_account_permission(KEY, "a1", &first)
                .await
                .unwrap();
            assert_eq!(allowed(&store).await, std::slice::from_ref(&first));
            assert_eq!(question(&store).await.id, asked.id);
            store
                .ask_account_permission(KEY, "a1", &second)
                .await
                .unwrap();
            assert!(allowed(&store).await.is_empty());

            // An answer about a service that is no longer asked about.
            assert!(!answer(&store, owner.id, &asked, true).await);
            assert!(answer(&store, owner.id, &question(&store).await, false).await);
            store
                .ask_account_permission(KEY, "a1", &second)
                .await
                .unwrap();
            let refused = question(&store).await;
            assert_eq!(refused.answer, PermissionAnswer::Refused);
            assert_eq!(refused.about, second);

            // Another permission has its own question and answer.
            let other = wants("lyrics", "two.example");
            store
                .ask_account_permission(KEY, "a1", &other)
                .await
                .unwrap();
            let all = store.account_permissions(KEY, "a1").await.unwrap();
            assert_eq!(all.len(), 2);
            assert!(answer(&store, owner.id, &all[1], true).await);
            assert_eq!(allowed(&store).await, [other]);

            store.revoke_credentials(KEY, "a1").await.unwrap();
            assert!(store
                .account_permissions(KEY, "a1")
                .await
                .unwrap()
                .is_empty());

            // An account the library does not hold is never asked about.
            store
                .ask_account_permission(KEY, "ghost", &first)
                .await
                .unwrap();
            assert!(store
                .account_permissions(KEY, "ghost")
                .await
                .unwrap()
                .is_empty());
        }
    }

    /// An answer goes with the person who gave it: whoever holds the account
    /// next is asked again, however the first link ended.
    #[tokio::test]
    async fn an_answer_ends_with_its_owners_link() {
        for profile in Profile::ALL {
            let store = sqlite::memory(profile).await.into_store();
            store
                .upsert_account(KEY, "a1", "us", None, true, "echo")
                .await
                .unwrap();
            let mut people = Vec::new();
            for name in ["first", "second"] {
                let person = store
                    .upsert_portal_identity("test", name, None)
                    .await
                    .unwrap();
                people.push(person.id);
            }
            store
                .ask_account_permission(KEY, "a1", &wants("device", "one.example"))
                .await
                .unwrap();
            for person in people {
                store.link_account(person, KEY, "a1", "echo").await.unwrap();
                let now = question(&store).await;
                assert_eq!(now.answer, PermissionAnswer::Asked);
                assert!(answer(&store, person, &now, true).await);
                assert_eq!(allowed(&store).await.len(), 1);
                account_links::Entity::delete_many()
                    .filter(account_links::Column::IdentityId.eq(person))
                    .exec(&store.db)
                    .await
                    .unwrap();
                assert!(allowed(&store).await.is_empty());
            }
        }
    }
}
