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

use super::sign_in_refresh::{RefreshLease, REFRESH_AHEAD};

/// How long before its access token expires a lookup account's sign-in is
/// refreshed.
pub const LOOKUP_REFRESH_AHEAD: Duration = REFRESH_AHEAD;

/// How long a sign-in whose expiry the storefront did not say is used
/// before the host asks again.
const LOOKUP_REFRESH_RECHECK: Duration = Duration::from_secs(15 * 60);

/// Longest one refresh may take before the call goes ahead with the stored
/// sign-in.
const LOOKUP_REFRESH_TIMEOUT: Duration = Duration::from_secs(30);

/// How soon a call checks again after another node held the refresh lease.
const LOOKUP_REFRESH_BUSY_RECHECK: Duration = Duration::from_secs(60);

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

    /// Makes the next refresh due `wait` from now, whatever the expiry.
    fn recheck_in(&self, wait: Duration) {
        let ahead = u64::try_from((LOOKUP_REFRESH_AHEAD + wait).as_millis()).unwrap_or(0);
        if let Ok(mut valid_until) = self.valid_until_ms.lock() {
            *valid_until = Some(now_ms().saturating_add(ahead));
        }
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
        // A refresh still running for an earlier call holds the lock: wait
        // for it at most as long as for a refresh, then call as stored.
        let Ok(held) = tokio::time::timeout(LOOKUP_REFRESH_TIMEOUT, lock.lock_owned()).await else {
            tracing::warn!(
                plugin = %self.plugin_key,
                "lookup account refresh skipped: another refresh is still running"
            );
            self.recheck_in(LOOKUP_REFRESH_BUSY_RECHECK);
            return;
        };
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
        // Nodes of one library share the account: a library lease makes one
        // of them refresh at a time, since the lock above is per process.
        let lease =
            match RefreshLease::try_take(store, &self.plugin_key, &self.account_id, held).await {
                Ok(Some(lease)) => lease,
                Ok(None) => {
                    tracing::debug!(
                        plugin = %self.plugin_key,
                        "lookup account refresh skipped: another node is refreshing"
                    );
                    self.recheck_in(LOOKUP_REFRESH_BUSY_RECHECK);
                    return;
                }
                Err(err) => {
                    tracing::warn!(
                        plugin = %self.plugin_key,
                        error = %err,
                        "lookup account refresh skipped: the refresh lease is unavailable"
                    );
                    self.recheck_in(LOOKUP_REFRESH_BUSY_RECHECK);
                    return;
                }
            };
        let scope = bookclerk_source::source_scope(store, source.as_ref());
        let account_id = self.account_id.clone();
        // The refresh runs on its own task, holding the account's lock and
        // lease: if this call stops waiting, the refresh still stores the
        // rotated token, since presenting the old one again can revoke the
        // chain.
        let refresh = bookclerk_config::task::spawn(async move {
            let answer = source
                .refresh_credentials(&scope, &account_id, LOOKUP_REFRESH_AHEAD)
                .await;
            lease.release().await;
            answer
        });
        let refreshed = match tokio::time::timeout(LOOKUP_REFRESH_TIMEOUT, refresh).await {
            Ok(Ok(answer)) => Ok(answer),
            Ok(Err(join)) => Ok(Err(bookclerk_source::SourceError::api(format!(
                "refresh task failed: {join}"
            )))),
            Err(elapsed) => Err(elapsed),
        };
        // `due` refreshes once the expiry is within the ahead window, so a
        // recheck stands for an expiry that far past the wait.
        let recheck = now_ms().saturating_add(
            u64::try_from((LOOKUP_REFRESH_AHEAD + LOOKUP_REFRESH_RECHECK).as_millis()).unwrap_or(0),
        );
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
                // It still runs: calls meanwhile go ahead as stored instead
                // of each waiting for it.
                self.recheck_in(LOOKUP_REFRESH_BUSY_RECHECK);
                return;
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
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use async_trait::async_trait;
    use bookclerk_integrations::IntegrationError;
    use bookclerk_library::{LibraryStore, SourceScope, UserRole};
    use bookclerk_plugin_manifest::{MetadataMethod, PluginManifest};
    use bookclerk_plugin_sdk::ExtensibleConfig;
    use bookclerk_source::{
        ContentSource, CredentialRefresh, FetchOptions, LoginOptions, PortalAuthMode, ScanOptions,
        ScanSummary, SourceAccount, SourceBrand, SourceError, SourceFetch, SourceRegistry,
    };
    use tokio::sync::RwLock;

    use super::{configured_account, LookupAccount};

    /// The provider's PluginKey in these tests.
    const KEY: &str = "local:lookup";

    /// The provider's instance in these tests.
    const INSTANCE: &str = "lookup-instance";

    /// How the storefront double answers `refreshCredentials`.
    #[derive(Clone, Copy)]
    enum Refresh {
        /// Renewed; the sign-in lasts a day.
        Renewed,
        /// The store refused the sign-in.
        Refused,
        /// Nothing renewed and no expiry said.
        Unknown,
        /// Never answers in time.
        Hangs,
    }

    /// Storefront side of the provider: counts refreshes.
    struct Store {
        /// What a refresh answers.
        refresh: Refresh,
        /// Refreshes asked.
        refreshes: AtomicUsize,
    }

    /// The double's brand (unused by these tests).
    const BRAND: SourceBrand = SourceBrand {
        id: "lookup",
        name: "Lookup",
        bg: "#000000",
        fg: "#ffffff",
        accent: "#888888",
        icon_url: "",
    };

    #[async_trait]
    impl ContentSource for Store {
        fn id(&self) -> &str {
            "lookup"
        }

        fn plugin_key(&self) -> &str {
            KEY
        }

        fn plugin_instance_id(&self) -> Option<&str> {
            Some(INSTANCE)
        }

        fn portal_auth_mode(&self) -> PortalAuthMode {
            PortalAuthMode::Oauth
        }

        fn portal_brand(&self) -> SourceBrand {
            BRAND
        }

        async fn login(
            &self,
            _scope: &SourceScope,
            _opts: LoginOptions,
        ) -> bookclerk_source::Result<SourceAccount> {
            Err(SourceError::api("not in these tests"))
        }

        async fn list_accounts(
            &self,
            _scope: &SourceScope,
        ) -> bookclerk_source::Result<Vec<SourceAccount>> {
            Ok(Vec::new())
        }

        async fn scan(
            &self,
            _scope: &SourceScope,
            _opts: ScanOptions,
        ) -> bookclerk_source::Result<ScanSummary> {
            Ok(ScanSummary::default())
        }

        async fn fetch_title(
            &self,
            _scope: &SourceScope,
            _account_id: &str,
            _title_id: &str,
            _opts: &FetchOptions,
        ) -> bookclerk_source::Result<SourceFetch> {
            Err(SourceError::api("not in these tests"))
        }

        async fn refresh_credentials(
            &self,
            _scope: &SourceScope,
            _account_id: &str,
            _within: std::time::Duration,
        ) -> bookclerk_source::Result<Option<CredentialRefresh>> {
            self.refreshes.fetch_add(1, Ordering::SeqCst);
            match self.refresh {
                Refresh::Renewed => Ok(Some(CredentialRefresh {
                    refreshed: true,
                    valid_until_unix_ms: Some(super::now_ms() + 24 * 3600 * 1000),
                })),
                Refresh::Refused => Err(SourceError::api("refused by the double")),
                Refresh::Unknown => Ok(None),
                Refresh::Hangs => {
                    tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
                    Ok(None)
                }
            }
        }
    }

    /// A provider manifest; `metadata` is its `[metadata]` table.
    fn manifest(metadata: &str) -> PluginManifest {
        toml::from_str(&format!(
            r#"
api_version = 3
id = "lookup"
runtime = "workerd"
entrypoints = ["metadata", "storefront"]

[vars]

[[settings]]
key = "lookup_account"
type = "account"

{metadata}

[capabilities.network]
mode = "deny"
"#
        ))
        .expect("manifest")
    }

    /// The `CONFIG` payload naming `account`.
    fn config(account: &str) -> ExtensibleConfig {
        ExtensibleConfig::json(&serde_json::json!({ "lookup_account": account }))
    }

    /// A store with the host schema, a master key, and the account
    /// `reader` signed in, with the process key lock the test must hold
    /// until it is done (another test may swap the process-wide key).
    async fn store() -> (tokio::sync::MutexGuard<'static, ()>, LibraryStore) {
        let dek = crate::PROCESS_DEK_TEST_LOCK.lock().await;
        let dir = tempfile::tempdir().expect("tempdir");
        bookclerk_library::configure_master_key(dir.path()).expect("master key");
        let db = bookclerk_plugin_database_sqlite::open_memory()
            .await
            .expect("memory store");
        bookclerk_library::apply_host_schema(&db)
            .await
            .expect("host schema");
        let store = LibraryStore::from_connection(db);
        store
            .upsert_account(KEY, "reader", "", None, false, "lookup")
            .await
            .expect("account");
        store
            .scope(KEY, KEY)
            .save_credentials_json("reader", &serde_json::json!({ "token": "t-1" }))
            .await
            .expect("credentials");
        (dek, store)
    }

    /// A lookup account over `store`, its storefront answering `refresh`.
    fn lookup(
        store: &LibraryStore,
        metadata: &str,
        account: &str,
        refresh: Refresh,
    ) -> (LookupAccount, Arc<Store>) {
        let source = Arc::new(Store {
            refresh,
            refreshes: AtomicUsize::new(0),
        });
        let mut registry = SourceRegistry::new();
        registry.register(Arc::clone(&source) as Arc<dyn ContentSource>);
        let lookup = LookupAccount::for_instance(
            &manifest(metadata),
            &config(account),
            Arc::new(RwLock::new(store.clone())),
            Arc::new(RwLock::new(registry)),
            KEY,
            INSTANCE,
        )
        .expect("a lookup account");
        (lookup, source)
    }

    /// The `[metadata]` table of a provider with a budget of 3 units, a
    /// lookup costing 2.
    const BUDGET: &str = "[metadata]\naccount = \"lookup\"\nunits_per_day = 3\n\
                          daily_share_percent = 100\n\n[metadata.call_units]\nlookup = 2\n";

    #[test]
    fn the_configured_account_comes_from_the_account_setting() {
        let manifest = manifest("");
        assert_eq!(configured_account(&manifest, &config(" reader ")), "reader");
        assert_eq!(
            configured_account(&manifest, &ExtensibleConfig::json(&serde_json::json!({}))),
            ""
        );
        assert_eq!(
            configured_account(&self::manifest_without_account(), &config("reader")),
            ""
        );
    }

    /// A manifest with no account setting.
    fn manifest_without_account() -> PluginManifest {
        toml::from_str(
            "api_version = 3\nid = \"plain\"\nruntime = \"workerd\"\n\
             entrypoints = [\"metadata\"]\n\n[capabilities.network]\nmode = \"deny\"\n",
        )
        .expect("manifest")
    }

    #[tokio::test]
    async fn only_a_lookup_table_makes_a_lookup_account() {
        let (_dek, store) = store().await;
        let none = LookupAccount::for_instance(
            &manifest(""),
            &config("reader"),
            Arc::new(RwLock::new(store)),
            Arc::new(RwLock::new(SourceRegistry::new())),
            KEY,
            INSTANCE,
        );
        assert!(none.is_none());
    }

    #[tokio::test]
    async fn no_account_chosen_hands_an_empty_credential() {
        let (_dek, store) = store().await;
        let (lookup, source) = lookup(&store, BUDGET, "", Refresh::Renewed);
        let credential = lookup.credential(MetadataMethod::Lookup).await.expect("ok");
        assert!(credential.account_id.is_empty());
        assert!(credential.credentials.is_empty());
        assert_eq!(source.refreshes.load(Ordering::SeqCst), 0);
        assert!(format!("{lookup:?}").contains("LookupAccount"));
    }

    #[tokio::test]
    async fn calls_carry_the_sign_in_refresh_once_and_stop_at_the_budget() {
        let (_dek, store) = store().await;
        let (lookup, source) = lookup(&store, BUDGET, "reader", Refresh::Renewed);
        let credential = lookup.credential(MetadataMethod::Lookup).await.expect("ok");
        assert_eq!(credential.account_id, "reader");
        assert!(credential.refresh_kept_elsewhere);
        let sent: serde_json::Value =
            serde_json::from_slice(&credential.credentials).expect("JSON credentials");
        assert_eq!(sent["token"], "t-1");
        // A search costs the default 1: the day holds 3.
        lookup.credential(MetadataMethod::Search).await.expect("ok");
        assert_eq!(source.refreshes.load(Ordering::SeqCst), 1, "refreshed once");
        match lookup.credential(MetadataMethod::Search).await {
            Err(IntegrationError::RateLimited { retry_after, .. }) => {
                let wait = retry_after.expect("a wait");
                assert!(wait <= std::time::Duration::from_secs(24 * 3600));
            }
            other => panic!("expected rate limited, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_refused_sign_in_refreshes_before_the_next_call() {
        let (_dek, store) = store().await;
        let (lookup, source) = lookup(
            &store,
            "[metadata]\naccount = \"lookup\"\n",
            "reader",
            Refresh::Renewed,
        );
        lookup.credential(MetadataMethod::Search).await.expect("ok");
        lookup.credential(MetadataMethod::Search).await.expect("ok");
        assert_eq!(source.refreshes.load(Ordering::SeqCst), 1);
        lookup.sign_in_refused();
        lookup.credential(MetadataMethod::Search).await.expect("ok");
        assert_eq!(source.refreshes.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_refused_or_unknown_refresh_rechecks_and_still_calls() {
        let (_dek, store) = store().await;
        for refresh in [Refresh::Refused, Refresh::Unknown] {
            let (lookup, source) = lookup(
                &store,
                "[metadata]\naccount = \"lookup\"\n",
                "reader",
                refresh,
            );
            lookup
                .credential(MetadataMethod::Editions)
                .await
                .expect("ok");
            lookup
                .credential(MetadataMethod::Editions)
                .await
                .expect("ok");
            assert_eq!(source.refreshes.load(Ordering::SeqCst), 1);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_refresh_that_hangs_gives_up_and_calls_with_the_stored_sign_in() {
        let (_dek, store) = store().await;
        let (lookup, source) = lookup(
            &store,
            "[metadata]\naccount = \"lookup\"\n",
            "reader",
            Refresh::Hangs,
        );
        let credential = lookup
            .credential(MetadataMethod::Chapters)
            .await
            .expect("ok");
        assert_eq!(credential.account_id, "reader");
        assert_eq!(source.refreshes.load(Ordering::SeqCst), 1);
        // The refresh keeps running, holding the account's lock: the next
        // call does not start a second one beside it.
        lookup
            .credential(MetadataMethod::Chapters)
            .await
            .expect("ok");
        assert_eq!(source.refreshes.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn another_node_refreshing_holds_this_one_back() {
        let (_dek, store) = store().await;
        bookclerk_control_plane::acquire_lease(
            &store,
            &crate::host::sign_in_refresh::refresh_lease_name(KEY, "reader"),
            "node-elsewhere",
            std::time::Duration::from_secs(300),
        )
        .await
        .expect("lease read")
        .expect("lease held");
        let (lookup, source) = lookup(
            &store,
            "[metadata]\naccount = \"lookup\"\n",
            "reader",
            Refresh::Renewed,
        );
        let credential = lookup.credential(MetadataMethod::Lookup).await.expect("ok");
        assert_eq!(credential.account_id, "reader", "calls as stored");
        lookup.credential(MetadataMethod::Lookup).await.expect("ok");
        assert_eq!(source.refreshes.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_lease_that_cannot_be_read_calls_with_the_stored_sign_in() {
        use sea_orm::ConnectionTrait as _;

        let (_dek, store) = store().await;
        store
            .db()
            .execute_unprepared("DROP TABLE library_leases")
            .await
            .expect("dropped");
        let (lookup, source) = lookup(
            &store,
            "[metadata]\naccount = \"lookup\"\n",
            "reader",
            Refresh::Renewed,
        );
        let credential = lookup.credential(MetadataMethod::Lookup).await.expect("ok");
        assert_eq!(credential.account_id, "reader", "calls as stored");
        assert_eq!(source.refreshes.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn no_storefront_still_calls_with_the_stored_sign_in() {
        let (_dek, store) = store().await;
        let lookup = LookupAccount::for_instance(
            &manifest("[metadata]\naccount = \"lookup\"\n"),
            &config("reader"),
            Arc::new(RwLock::new(store)),
            Arc::new(RwLock::new(SourceRegistry::new())),
            KEY,
            INSTANCE,
        )
        .expect("a lookup account");
        let credential = lookup.credential(MetadataMethod::Lookup).await.expect("ok");
        assert_eq!(credential.account_id, "reader");
    }

    #[tokio::test]
    async fn an_account_with_no_sign_in_fails() {
        let (_dek, store) = store().await;
        store
            .upsert_account(KEY, "gone", "", None, false, "lookup")
            .await
            .expect("account");
        let (lookup, _) = lookup(
            &store,
            "[metadata]\naccount = \"lookup\"\n",
            "gone",
            Refresh::Unknown,
        );
        let err = lookup
            .credential(MetadataMethod::Lookup)
            .await
            .expect_err("no sign-in");
        assert!(err.to_string().contains("not connected"), "{err}");
    }

    #[tokio::test]
    async fn a_members_own_account_is_refused() {
        let (_dek, store) = store().await;
        let user = store
            .create_user(UserRole::Member, Some("member"), None)
            .await
            .expect("user");
        let identity = store
            .ensure_local_portal_identity(user.id, Some("member"))
            .await
            .expect("identity");
        store
            .link_account(identity.id, KEY, "reader", "lookup")
            .await
            .expect("link");
        let (lookup, source) = lookup(&store, BUDGET, "reader", Refresh::Renewed);
        let err = lookup
            .credential(MetadataMethod::Lookup)
            .await
            .expect_err("a member's account");
        assert!(err.to_string().contains("member's own account"), "{err}");
        assert_eq!(source.refreshes.load(Ordering::SeqCst), 0);
        assert_eq!(
            store
                .account_units_used(KEY, "reader", chrono::Utc::now())
                .await
                .expect("usage"),
            0,
            "nothing charged"
        );
    }
}
