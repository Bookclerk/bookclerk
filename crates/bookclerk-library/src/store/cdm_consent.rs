//! The owner's permission to get a Widevine device file from an outside
//! service, per store account (`docs/server/stores.md#the-widevine-cdm`).
//!
//! Getting the file sends the service a request signed with the account's
//! sign-in, so nothing is sent until the account's owner allows it. The
//! question is asked the first time a download needs the file: the host
//! records it here, and the owner answers it on the Accounts page. An
//! answer covers the service it was asked about and no other, and counts
//! only while whoever gave it is linked to the account: however the account
//! changes hands, its next owner is asked again.

use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

use super::{now_str, LibraryStore};
use crate::entities::{account_cdm_consent, account_links};
use crate::error::{LibraryError, Result};
use crate::store_support::{batch, bump, LiveTopic};

/// Wire spelling of [`CdmService::Default`].
const DEFAULT_SERVICE: &str = "default";

/// The outside service that hands out Widevine device files, from the
/// `output.widevine_cdm_provider` setting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CdmService {
    /// The one the storefront plugin knows (AudibleCdm for Audible).
    Default,
    /// The service at this URL.
    Url(String),
}

impl CdmService {
    /// The service `output.widevine_cdm_provider` names.
    ///
    /// # Arguments
    ///
    /// * `setting` - The setting's value; `None` when it is not set.
    ///
    /// # Returns
    ///
    /// `None` when the setting turns the service off (`off` or empty).
    #[must_use]
    pub fn from_setting(setting: Option<&str>) -> Option<Self> {
        let Some(value) = setting.map(str::trim) else {
            return Some(Self::Default);
        };
        if value.is_empty() || value.eq_ignore_ascii_case("off") {
            None
        } else if value.eq_ignore_ascii_case(DEFAULT_SERVICE) {
            Some(Self::Default)
        } else {
            Some(Self::Url(value.to_owned()))
        }
    }

    /// The spelling stored here and sent to the plugin
    /// (`FetchOptions.widevineCdmProvider`): `default` or the URL.
    #[must_use]
    pub fn as_wire(&self) -> &str {
        match self {
            Self::Default => DEFAULT_SERVICE,
            Self::Url(url) => url,
        }
    }

    /// The host name (and port) of a [`Self::Url`] service, to show the
    /// owner; never the URL, which may hold a key.
    ///
    /// # Returns
    ///
    /// `None` for [`Self::Default`] and for a value that is not a URL with
    /// a host.
    #[must_use]
    pub fn host(&self) -> Option<String> {
        match self {
            Self::Default => None,
            Self::Url(url) => {
                let (_, rest) = url.split_once("://")?;
                let authority = rest.split(['/', '?', '#', '\\']).next()?;
                let host = authority.rsplit('@').next()?;
                (!host.is_empty()).then(|| host.to_owned())
            }
        }
    }
}

/// What an account's owner said about a [`CdmService`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CdmAnswer {
    /// A download needed the service and the account's current owner has not
    /// answered yet.
    Asked,
    /// The owner allows it.
    Allowed,
    /// The owner refused it.
    Refused,
}

impl CdmAnswer {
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
pub struct CdmQuestionId(String);

impl CdmQuestionId {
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

/// The question put to one account's owner, and their answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CdmConsent {
    /// Which question this is.
    pub question: CdmQuestionId,
    /// The service the owner was asked about.
    pub service: CdmService,
    /// What they answered.
    pub answer: CdmAnswer,
}

impl LibraryStore {
    /// The question put to an account's owner, once a download asked it.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn cdm_consent(
        &self,
        plugin_key: &str,
        account_id: &str,
    ) -> Result<Option<CdmConsent>> {
        let Some(row) = account_cdm_consent::Entity::find()
            .filter(account_cdm_consent::Column::PluginKey.eq(plugin_key))
            .filter(account_cdm_consent::Column::AccountId.eq(account_id))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        let Some(service) = CdmService::from_setting(Some(&row.service)) else {
            return Ok(None);
        };
        let owner_answered = match (row.allowed, row.answered_by) {
            (Some(_), Some(identity_id)) => account_links::Entity::find()
                .filter(account_links::Column::IdentityId.eq(identity_id))
                .filter(account_links::Column::PluginKey.eq(plugin_key))
                .filter(account_links::Column::AccountId.eq(account_id))
                .one(&self.db)
                .await
                .map_err(LibraryError::Orm)?
                .is_some(),
            _ => false,
        };
        let answer = match row.allowed {
            Some(1) if owner_answered => CdmAnswer::Allowed,
            Some(_) if owner_answered => CdmAnswer::Refused,
            _ => CdmAnswer::Asked,
        };
        Ok(Some(CdmConsent { question: CdmQuestionId(row.question), service, answer }))
    }

    /// Whether the account's owner allows `service`. An answer about
    /// another service does not count.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn cdm_service_allowed(
        &self,
        plugin_key: &str,
        account_id: &str,
        service: &CdmService,
    ) -> Result<bool> {
        Ok(self
            .cdm_consent(plugin_key, account_id)
            .await?
            .is_some_and(|c| c.answer == CdmAnswer::Allowed && c.service == *service))
    }

    /// Asks the account's owner about `service`, because a download needed
    /// it. An answer they already gave about the same service stands; one
    /// about another service is dropped and asked again.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError`] when the write fails.
    pub async fn ask_cdm_consent(
        &self,
        plugin_key: &str,
        account_id: &str,
        service: &CdmService,
    ) -> Result<()> {
        let now = now_str();
        let service = service.as_wire();
        let question = uuid::Uuid::new_v4().to_string();
        self.execute_host_batch(batch::request(
            &format!("cdm-consent-ask-{}", uuid::Uuid::new_v4()),
            vec![
                batch::exec(
                    "UPDATE account_cdm_consent SET service = ?, question = ?, \
                     allowed = NULL, answered_by = NULL, updated_at = ? \
                     WHERE plugin_key = ? AND account_id = ? AND service <> ?",
                    vec![
                        batch::text(service),
                        batch::text(&question),
                        batch::text(&now),
                        batch::text(plugin_key),
                        batch::text(account_id),
                        batch::text(service),
                    ],
                ),
                batch::exec(
                    "INSERT OR IGNORE INTO account_cdm_consent \
                     (plugin_key, account_id, service, question, allowed, updated_at) \
                     SELECT ?, ?, ?, ?, NULL, ? WHERE 1 = 1 AND EXISTS \
                     (SELECT 1 FROM accounts WHERE plugin_key = ? AND account_id = ?)",
                    vec![
                        batch::text(plugin_key),
                        batch::text(account_id),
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

    /// Forgets the question and its answer, because the account is revoked.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the write fails.
    pub(crate) async fn forget_cdm_consent(
        &self,
        plugin_key: &str,
        account_id: &str,
    ) -> Result<()> {
        account_cdm_consent::Entity::delete_many()
            .filter(account_cdm_consent::Column::PluginKey.eq(plugin_key))
            .filter(account_cdm_consent::Column::AccountId.eq(account_id))
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(())
    }

    /// Records the owner's answer to the question they were asked.
    ///
    /// The write is guarded on `identity_id` still being linked to the
    /// account, so only its owner answers.
    ///
    /// # Arguments
    ///
    /// * `identity_id` - The portal identity that answers.
    /// * `plugin_key` - The account's plugin.
    /// * `account_id` - The account.
    /// * `question` - The question the owner was shown.
    /// * `allowed` - Whether its service may be asked for a device file.
    ///
    /// # Returns
    ///
    /// `false` when `question` is not the account's current one, or the
    /// account is not this identity's.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError`] when the write fails.
    pub async fn answer_cdm_consent(
        &self,
        identity_id: i64,
        plugin_key: &str,
        account_id: &str,
        question: &CdmQuestionId,
        allowed: bool,
    ) -> Result<bool> {
        let reply = self
            .execute_host_batch(batch::request(
                &format!("cdm-consent-answer-{}", uuid::Uuid::new_v4()),
                vec![
                    batch::exec(
                    "UPDATE account_cdm_consent SET allowed = ?, answered_by = ?, \
                     updated_at = ? \
                     WHERE plugin_key = ? AND account_id = ? AND question = ? AND EXISTS \
                     (SELECT 1 FROM account_links WHERE identity_id = ? \
                      AND plugin_key = ? AND account_id = ?)",
                    vec![
                        batch::int(i64::from(allowed)),
                        batch::int(identity_id),
                        batch::text(&now_str()),
                        batch::text(plugin_key),
                        batch::text(account_id),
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
    use super::{account_links, CdmAnswer, CdmQuestionId, CdmService, LibraryStore};
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
    use crate::store_support::LiveTopic;
    use crate::test_support::{sqlite, Profile};

    const KEY: &str = "plugin:audible";

    /// The id of the question account `a1` is asked now.
    async fn question(store: &LibraryStore) -> CdmQuestionId {
        store.cdm_consent(KEY, "a1").await.unwrap().unwrap().question
    }

    #[test]
    fn the_setting_names_a_service_or_turns_it_off() {
        assert_eq!(CdmService::from_setting(None), Some(CdmService::Default));
        assert_eq!(
            CdmService::from_setting(Some("Default")),
            Some(CdmService::Default)
        );
        for off in ["", "  ", "off", "OFF"] {
            assert_eq!(CdmService::from_setting(Some(off)), None);
        }
        let own = CdmService::from_setting(Some(" https://cdm.example/x?key=secret ")).unwrap();
        assert_eq!(own.as_wire(), "https://cdm.example/x?key=secret");
        assert_eq!(own.host().as_deref(), Some("cdm.example"));
        let signed = CdmService::Url("https://user:pass@cdm.example:8443?k=1".into());
        assert_eq!(signed.host().as_deref(), Some("cdm.example:8443"));
        assert_eq!(CdmService::Url("libation".into()).host(), None);
        assert_eq!(CdmService::Default.host(), None);
    }

    /// Nothing is allowed until the owner says so, and an answer covers the
    /// service it was asked about only.
    #[tokio::test]
    async fn an_answer_covers_its_own_service_and_stands_until_that_changes() {
        let own = CdmService::Url("https://cdm.example/".into());
        for profile in Profile::ALL {
            let store = sqlite::memory(profile).await.into_store();
            store
                .upsert_account(KEY, "a1", "us", None, true, "audible")
                .await
                .unwrap();
            let owner = store
                .upsert_portal_identity("test", "owner", None)
                .await
                .unwrap();
            let allowed = |service: CdmService| {
                let store = store.clone();
                async move {
                    store
                        .cdm_service_allowed(KEY, "a1", &service)
                        .await
                        .unwrap()
                }
            };
            assert!(!allowed(CdmService::Default).await);
            let before = store.topic_counter(LiveTopic::Accounts).await.unwrap();
            store
                .ask_cdm_consent(KEY, "a1", &CdmService::Default)
                .await
                .unwrap();
            let asked = store.topic_counter(LiveTopic::Accounts).await.unwrap();
            assert_ne!(before, asked, "an open Accounts page hears of it");
            assert!(!allowed(CdmService::Default).await, "asked is not allowed");
            let first = question(&store).await;
            // Someone the account is not linked to answers nothing.
            assert!(!store
                .answer_cdm_consent(owner.id, KEY, "a1", &first, true)
                .await
                .unwrap());
            store
                .link_account(owner.id, KEY, "a1", "audible")
                .await
                .unwrap();
            assert!(store
                .answer_cdm_consent(owner.id, KEY, "a1", &first, true)
                .await
                .unwrap());
            assert!(allowed(CdmService::Default).await);
            assert!(!allowed(own.clone()).await, "another service");

            // The same question again keeps the answer; another drops it.
            store
                .ask_cdm_consent(KEY, "a1", &CdmService::Default)
                .await
                .unwrap();
            assert!(allowed(CdmService::Default).await);
            assert_eq!(question(&store).await, first);
            store.ask_cdm_consent(KEY, "a1", &own).await.unwrap();
            assert!(!allowed(own.clone()).await);
            assert!(!allowed(CdmService::Default).await);

            // An answer about a service that is no longer asked about.
            assert!(!store
                .answer_cdm_consent(owner.id, KEY, "a1", &first, true)
                .await
                .unwrap());
            assert!(store
                .answer_cdm_consent(owner.id, KEY, "a1", &question(&store).await, false)
                .await
                .unwrap());
            store.ask_cdm_consent(KEY, "a1", &own).await.unwrap();
            let consent = store.cdm_consent(KEY, "a1").await.unwrap().unwrap();
            assert_eq!(consent.answer, CdmAnswer::Refused);
            assert_eq!(consent.service, own);

            store.revoke_credentials(KEY, "a1").await.unwrap();
            assert!(store.cdm_consent(KEY, "a1").await.unwrap().is_none());

            // An account the library does not hold is never asked about.
            store.ask_cdm_consent(KEY, "ghost", &own).await.unwrap();
            assert!(store.cdm_consent(KEY, "ghost").await.unwrap().is_none());
        }
    }

    /// An answer goes with the person who gave it: whoever holds the account
    /// next is asked again, however the first link ended.
    #[tokio::test]
    async fn an_answer_ends_with_its_owners_link() {
        for profile in Profile::ALL {
            let store = sqlite::memory(profile).await.into_store();
            store
                .upsert_account(KEY, "a1", "us", None, true, "audible")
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
            let service = CdmService::Default;
            store.ask_cdm_consent(KEY, "a1", &service).await.unwrap();
            for person in people {
                store
                    .link_account(person, KEY, "a1", "audible")
                    .await
                    .unwrap();
                let now = store.cdm_consent(KEY, "a1").await.unwrap().unwrap();
                assert_eq!(now.answer, CdmAnswer::Asked);
                assert!(store
                    .answer_cdm_consent(person, KEY, "a1", &now.question, true)
                    .await
                    .unwrap());
                assert!(store.cdm_service_allowed(KEY, "a1", &service).await.unwrap());
                account_links::Entity::delete_many()
                    .filter(account_links::Column::IdentityId.eq(person))
                    .exec(&store.db)
                    .await
                    .unwrap();
                assert!(!store.cdm_service_allowed(KEY, "a1", &service).await.unwrap());
            }
        }
    }
}
