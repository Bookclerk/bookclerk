//! The account a metadata provider looks up as (`[metadata] account =
//! "lookup"`).
//!
//! The instance's `type = "account"` setting names one of the plugin's own
//! connected accounts: one nobody linked (an operator connected it) or one
//! an owner or administrator linked. A member's own account is theirs, so
//! calls fail rather than run as it. Before each metadata call the host:
//!
//! 1. charges the call's declared units to the account's UTC day
//!    (`[metadata].units_per_day` times its daily share), refusing the call
//!    as rate limited until the next UTC midnight once the share is spent;
//! 2. refreshes the sign-in ahead of expiry through the plugin's own
//!    storefront (`ContentSource::refresh_credentials`), holding the
//!    account's process-wide refresh lock, so a store whose refresh tokens
//!    are single-use never sees one presented twice;
//! 3. hands the sealed credential on the call (`credential` on the metadata
//!    params) with `refreshKeptElsewhere` set: the guest never refreshes
//!    during a lookup, because it has no way to hand a refreshed sign-in
//!    back from one.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use bookclerk_integrations::IntegrationError;
use bookclerk_library::LibraryStore;
use bookclerk_plugin_manifest::{MetadataAccountUse, MetadataBudget, MetadataMethod};
use bookclerk_plugin_sdk::AccountCredential;
use bookclerk_source::SourceRegistry;
use tokio::sync::RwLock;

/// How long before its access token expires a lookup account's sign-in is
/// refreshed.
pub const LOOKUP_REFRESH_AHEAD: Duration = Duration::from_secs(30 * 60);

/// How long a sign-in whose expiry the storefront did not say is used
/// before the host asks again.
const LOOKUP_REFRESH_RECHECK: Duration = Duration::from_secs(15 * 60);

/// Longest one refresh may take before the call goes ahead with the stored
/// sign-in.
const LOOKUP_REFRESH_TIMEOUT: Duration = Duration::from_secs(30);

/// The account one metadata provider instance looks up as, and its daily
/// budget.
pub struct LookupAccount {
    /// The library, for the sealed credential and the usage ledger.
    store: Arc<RwLock<LibraryStore>>,
    /// The node's storefronts, for the plugin's own refresh.
    sources: Arc<RwLock<SourceRegistry>>,
    /// The plugin's PluginKey (accounts are keyed by it).
    plugin_key: String,
    /// The provider's instance, whose storefront side refreshes.
    instance_id: String,
    /// The account the instance's account setting names; empty for none.
    account_id: String,
    /// The daily budget, when the manifest declares one.
    budget: Option<MetadataBudget>,
    /// When the sign-in last known here expires, UTC Unix milliseconds;
    /// `None` until a refresh said, or after the provider refused it.
    valid_until_ms: Mutex<Option<u64>>,
    /// Until when the account is known to be one the library may look up
    /// as, UTC Unix milliseconds; `None` until checked.
    serves_until_ms: Mutex<Option<u64>>,
}

impl std::fmt::Debug for LookupAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LookupAccount")
            .field("plugin_key", &self.plugin_key)
            .field("instance_id", &self.instance_id)
            .field("account_id", &self.account_id)
            .finish_non_exhaustive()
    }
}

/// The account id the instance's `type = "account"` setting holds in its
/// `CONFIG` payload; empty when unset or unreadable.
///
/// # Arguments
///
/// * `manifest` - The plugin's manifest (names the account setting).
/// * `config` - The `CONFIG` payload the guest was opened with.
#[must_use]
pub fn configured_account(
    manifest: &bookclerk_plugin_manifest::PluginManifest,
    config: &bookclerk_plugin_sdk::ExtensibleConfig,
) -> String {
    let Some(spec) = manifest
        .settings
        .iter()
        .find(|spec| spec.kind == bookclerk_plugin_abi::SettingKind::Account)
    else {
        return String::new();
    };
    serde_json::from_slice::<serde_json::Value>(&config.payload)
        .ok()
        .and_then(|doc| {
            doc.get(&spec.key)?
                .as_str()
                .map(str::trim)
                .map(String::from)
        })
        .unwrap_or_default()
}

impl LookupAccount {
    /// The lookup account of one provider instance, when its manifest
    /// declares `[metadata] account = "lookup"`.
    ///
    /// # Arguments
    ///
    /// * `manifest` - The plugin's manifest.
    /// * `config` - The `CONFIG` payload the guest was opened with.
    /// * `store` - The library.
    /// * `sources` - The node's storefronts.
    /// * `plugin_key` - The plugin's PluginKey.
    /// * `instance_id` - The provider's instance.
    #[must_use]
    pub fn for_instance(
        manifest: &bookclerk_plugin_manifest::PluginManifest,
        config: &bookclerk_plugin_sdk::ExtensibleConfig,
        store: Arc<RwLock<LibraryStore>>,
        sources: Arc<RwLock<SourceRegistry>>,
        plugin_key: &str,
        instance_id: &str,
    ) -> Option<Self> {
        let metadata = manifest.metadata.as_ref()?;
        match metadata.account? {
            MetadataAccountUse::Lookup => {}
        }
        Some(Self {
            store,
            sources,
            plugin_key: plugin_key.to_string(),
            instance_id: instance_id.to_string(),
            account_id: configured_account(manifest, config),
            budget: metadata.budget(),
            valid_until_ms: Mutex::new(None),
            serves_until_ms: Mutex::new(None),
        })
    }

    /// The credential one call of `method` carries, after charging its
    /// units and refreshing the sign-in when it is about to lapse.
    ///
    /// # Returns
    ///
    /// An empty credential (`accountId` "") when no account is chosen; the
    /// provider answers as it does for no account.
    ///
    /// # Errors
    ///
    /// [`IntegrationError::RateLimited`] until the next UTC midnight when
    /// the day's share is spent, or [`IntegrationError::Message`] when the
    /// chosen account has no stored sign-in or the library cannot be read.
    pub async fn credential(
        &self,
        method: MetadataMethod,
    ) -> bookclerk_integrations::Result<AccountCredential> {
        if self.account_id.is_empty() {
            return Ok(AccountCredential::default());
        }
        let store = self.store.read().await.clone();
        self.check_serves(&store).await?;
        if let Some(budget) = &self.budget {
            let now = chrono::Utc::now();
            let charged = store
                .charge_account_units(
                    &self.plugin_key,
                    &self.account_id,
                    now,
                    budget.cost(method),
                    budget.units_per_day,
                )
                .await
                .map_err(|err| IntegrationError::message(err.to_string()))?;
            if !charged {
                let wait = (bookclerk_library::next_usage_day(now) - now)
                    .to_std()
                    .unwrap_or(Duration::from_secs(60));
                return Err(IntegrationError::RateLimited {
                    message: format!(
                        "today's lookup share of account `{}` is spent",
                        self.account_id
                    ),
                    retry_after: Some(wait),
                });
            }
        }
        self.refresh_ahead(&store).await;
        let scope = store.scope(&self.plugin_key, &self.plugin_key);
        let stored = scope
            .load_credentials_json(&self.account_id)
            .await
            .map_err(|err| IntegrationError::message(err.to_string()))?
            .ok_or_else(|| {
                IntegrationError::message(format!(
                    "lookup account `{}` is not connected; sign in from Accounts",
                    self.account_id
                ))
            })?;
        let credentials = bookclerk_source::abi::credentials_to_bytes(&stored)
            .map_err(|err| IntegrationError::message(err.to_string()))?;
        Ok(AccountCredential {
            account_id: self.account_id.clone(),
            credentials,
            refresh_kept_elsewhere: true,
        })
    }

    /// Checks, at most every [`LOOKUP_REFRESH_RECHECK`], that the account
    /// is one the library may look up as
    /// ([`LibraryStore::account_serves_lookups`]).
    ///
    /// # Errors
    ///
    /// [`IntegrationError::Message`] when only members linked the account,
    /// or the library cannot be read.
    async fn check_serves(&self, store: &LibraryStore) -> bookclerk_integrations::Result<()> {
        let now = now_ms();
        let known = self
            .serves_until_ms
            .lock()
            .ok()
            .and_then(|until| *until)
            .is_some_and(|until| now < until);
        if known {
            return Ok(());
        }
        let serves = store
            .account_serves_lookups(&self.plugin_key, &self.account_id)
            .await
            .map_err(|err| IntegrationError::message(err.to_string()))?;
        if !serves {
            return Err(IntegrationError::message(format!(
                "lookup account `{}` is a member's own account; pick one an administrator \
                 connected",
                self.account_id
            )));
        }
        if let Ok(mut until) = self.serves_until_ms.lock() {
            *until = Some(
                now.saturating_add(u64::try_from(LOOKUP_REFRESH_RECHECK.as_millis()).unwrap_or(0)),
            );
        }
        Ok(())
    }

    /// Forgets the sign-in's known expiry after the provider refused it, so
    /// the next call refreshes first.
    pub fn sign_in_refused(&self) {
        if let Ok(mut valid_until) = self.valid_until_ms.lock() {
            *valid_until = None;
        }
    }

    /// True when the sign-in should be refreshed before a call at
    /// `now_ms`: its expiry is unknown or within [`LOOKUP_REFRESH_AHEAD`].
    fn due(&self, now_ms: u64) -> bool {
        let ahead = u64::try_from(LOOKUP_REFRESH_AHEAD.as_millis()).unwrap_or(u64::MAX);
        match self.valid_until_ms.lock() {
            Ok(valid_until) => {
                valid_until.is_none_or(|until| until <= now_ms.saturating_add(ahead))
            }
            Err(_) => true,
        }
    }

    /// Refreshes the sign-in through the plugin's storefront when it is
    /// due, under the account's refresh lock. A failed refresh is logged and
    /// the call goes ahead with the stored sign-in.
    async fn refresh_ahead(&self, store: &LibraryStore) {
        if !self.due(now_ms()) {
            return;
        }
        let lock = bookclerk_source::account_refresh_lock(&self.plugin_key, &self.account_id);
        let _held = lock.lock().await;
        // Another call may have refreshed while this one waited.
        if !self.due(now_ms()) {
            return;
        }
        let source = self
            .sources
            .read()
            .await
            .route(&self.plugin_key, Some(&self.instance_id));
        let Some(source) = source else {
            tracing::warn!(
                plugin = %self.plugin_key,
                "lookup account refresh skipped: the provider's storefront is not registered"
            );
            return;
        };
        let scope = bookclerk_source::source_scope(store, source.as_ref());
        let refreshed = tokio::time::timeout(
            LOOKUP_REFRESH_TIMEOUT,
            source.refresh_credentials(&scope, &self.account_id, LOOKUP_REFRESH_AHEAD),
        )
        .await;
        let recheck =
            now_ms().saturating_add(u64::try_from(LOOKUP_REFRESH_RECHECK.as_millis()).unwrap_or(0));
        let valid_until = match refreshed {
            Ok(Ok(Some(refresh))) => match refresh.valid_until_unix_ms {
                // A newer sign-in replaced the one refreshed: ask again soon.
                Some(0) | None => Some(recheck),
                Some(until) => Some(until),
            },
            Ok(Ok(None)) => Some(recheck),
            Ok(Err(err)) => {
                tracing::warn!(
                    plugin = %self.plugin_key,
                    error = %err,
                    "lookup account refresh failed"
                );
                Some(recheck)
            }
            Err(_) => {
                tracing::warn!(
                    plugin = %self.plugin_key,
                    "lookup account refresh took longer than {} s",
                    LOOKUP_REFRESH_TIMEOUT.as_secs()
                );
                None
            }
        };
        if let Ok(mut slot) = self.valid_until_ms.lock() {
            *slot = valid_until;
        }
    }
}

/// The current time in UTC Unix milliseconds.
fn now_ms() -> u64 {
    u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use bookclerk_plugin_sdk::ExtensibleConfig;

    use super::configured_account;

    #[test]
    fn the_configured_account_comes_from_the_account_setting() {
        let manifest: bookclerk_plugin_manifest::PluginManifest = toml::from_str(
            r#"
api_version = 3
id = "lookup"
runtime = "workerd"
entrypoints = ["metadata", "storefront"]

[vars]

[[settings]]
key = "lookup_account"
type = "account"

[capabilities.network]
mode = "deny"
"#,
        )
        .expect("manifest");
        let config = |doc: serde_json::Value| ExtensibleConfig::json(&doc);
        assert_eq!(
            configured_account(
                &manifest,
                &config(serde_json::json!({ "lookup_account": " reader " }))
            ),
            "reader"
        );
        assert_eq!(
            configured_account(&manifest, &config(serde_json::json!({}))),
            ""
        );
    }
}
