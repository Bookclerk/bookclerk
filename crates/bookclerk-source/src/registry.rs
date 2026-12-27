//! In-process registry of installed [`crate::ContentSource`] implementations.
//!
//! # Audience
//!
//! Host startup / CLI code that registers first-party sources and runs
//! multi-source scans.

use std::collections::HashMap;
use std::sync::Arc;

use bookclerk_library::{LibraryStore, SourceScope};

use crate::traits::ContentSource;
use crate::{AccountMatch, ScanOptions, ScanSummary, SourceAccount};
use crate::{Result, SourceError};

/// Maps a registry address to an installed [`ContentSource`].
///
/// A deployed source is addressed by [`ContentSource::plugin_instance_id`].
/// A source with no instance id is addressed by [`ContentSource::plugin_key`].
/// A plugin key or display alias that several instances share routes to the
/// plugin's default instance (see [`Self::set_default_instance`]); a job may
/// pin another instance through [`Self::route`]. Nothing fails closed on a
/// shared key: accounts belong to the plugin, so any instance may serve them.
#[derive(Clone, Default)]
pub struct SourceRegistry {
    /// Installed sources keyed by instance id, or by plugin key when unset.
    sources: HashMap<String, Arc<dyn ContentSource>>,
    /// Default instance id per plugin key, from `plugin_instance_defaults`.
    default_instances: HashMap<String, String>,
}

impl SourceRegistry {
    /// Empty registry with no sources registered.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Register (or replace) a source at its instance id, or its PluginKey.
    ///
    /// A second instance of the same plugin key stays in the map. Re-registering
    /// the same instance id replaces that guest only.
    pub fn register(&mut self, source: Arc<dyn ContentSource>) {
        let key = registry_address(source.as_ref()).to_string();
        self.sources.insert(key, source);
    }

    /// Drops the source registered under `plugin_instance_id`.
    ///
    /// Other instances of the same plugin key stay. Returns whether a row was removed.
    pub fn remove_instance(&mut self, plugin_instance_id: &str) -> bool {
        if plugin_instance_id.is_empty() {
            return false;
        }
        self.sources.remove(plugin_instance_id).is_some()
    }

    /// Names the instance a bare plugin key or alias routes to when several
    /// instances of `plugin_key` are registered.
    pub fn set_default_instance(&mut self, plugin_key: &str, plugin_instance_id: &str) {
        self.default_instances
            .insert(plugin_key.to_string(), plugin_instance_id.to_string());
    }

    /// Default instance id recorded for `plugin_key`, if any.
    #[must_use]
    pub fn default_instance(&self, plugin_key: &str) -> Option<&str> {
        self.default_instances.get(plugin_key).map(String::as_str)
    }

    /// Look up a source by plugin instance id, PluginKey, or display alias.
    ///
    /// An instance id matches that deployed source. A plugin key or alias
    /// shared by several instances of **one** plugin routes to the default
    /// instance, else the lowest instance id, so a bare key always resolves
    /// while any instance is registered. An alias that two different plugins
    /// claim is ambiguous and resolves to nothing: the caller names the
    /// PluginKey or an instance id instead.
    #[must_use]
    pub fn get(&self, id_or_alias: &str) -> Option<Arc<dyn ContentSource>> {
        self.route(id_or_alias, None)
    }

    /// [`Self::get`] with an optional pinned instance.
    ///
    /// `preferred_instance` must be a registered instance of the plugin that
    /// `id_or_alias` names; a pin for another plugin, or an unknown id, yields
    /// `None` rather than silently falling back.
    #[must_use]
    pub fn route(
        &self,
        id_or_alias: &str,
        preferred_instance: Option<&str>,
    ) -> Option<Arc<dyn ContentSource>> {
        let mut matches = self.matches(id_or_alias);
        if let Some(pin) = preferred_instance.map(str::trim).filter(|p| !p.is_empty()) {
            return matches
                .into_iter()
                .find(|s| s.plugin_instance_id() == Some(pin));
        }
        match matches.len() {
            0 => None,
            1 => Some(matches.remove(0)),
            _ => {
                let key = matches[0].plugin_key().to_string();
                if matches.iter().any(|s| s.plugin_key() != key) {
                    return None;
                }
                if let Some(default) = self.default_instances.get(&key) {
                    if let Some(found) = matches
                        .iter()
                        .find(|s| s.plugin_instance_id() == Some(default.as_str()))
                    {
                        return Some(found.clone());
                    }
                }
                matches.sort_by(|a, b| {
                    a.plugin_instance_id()
                        .unwrap_or("")
                        .cmp(b.plugin_instance_id().unwrap_or(""))
                });
                Some(matches.remove(0))
            }
        }
    }

    /// Sources whose instance id, PluginKey, display alias, or extra aliases match.
    ///
    /// An exact registry address (instance id, or plugin key for a source with
    /// no instance) is one hit. Otherwise every key and alias match is returned
    /// and [`Self::route`] picks one.
    fn matches(&self, id_or_alias: &str) -> Vec<Arc<dyn ContentSource>> {
        let needle = id_or_alias.trim();
        if needle.is_empty() {
            return Vec::new();
        }
        if let Some(s) = self.sources.get(needle) {
            return vec![s.clone()];
        }
        let lower = needle.to_ascii_lowercase();
        self.sources
            .values()
            .filter(|s| {
                s.plugin_instance_id().is_some_and(|id| id == needle)
                    || s.plugin_key() == needle
                    || s.id().eq_ignore_ascii_case(&lower)
                    || s.aliases().iter().any(|a| a.eq_ignore_ascii_case(&lower))
            })
            .cloned()
            .collect()
    }

    /// Look up a source or return [`crate::SourceError::Api`] when missing.
    ///
    /// # Errors
    ///
    /// Returns an API error when `id_or_alias` is not registered.
    pub fn require(&self, id_or_alias: &str) -> Result<Arc<dyn ContentSource>> {
        self.require_routed(id_or_alias, None)
    }

    /// [`Self::require`] with an optional pinned instance.
    ///
    /// # Errors
    ///
    /// Returns an API error when nothing is registered under `id_or_alias`,
    /// or when `preferred_instance` is not one of its instances.
    pub fn require_routed(
        &self,
        id_or_alias: &str,
        preferred_instance: Option<&str>,
    ) -> Result<Arc<dyn ContentSource>> {
        if let Some(found) = self.route(id_or_alias, preferred_instance) {
            return Ok(found);
        }
        let matches = self.matches(id_or_alias);
        if matches.is_empty() {
            return Err(SourceError::api(format!(
                "content source `{id_or_alias}` is not registered"
            )));
        }
        if let Some(pin) = preferred_instance.filter(|p| !p.trim().is_empty()) {
            return Err(SourceError::api(format!(
                "plugin instance `{pin}` is not a registered instance of `{id_or_alias}`"
            )));
        }
        let mut keys: Vec<&str> = matches.iter().map(|s| s.plugin_key()).collect();
        keys.sort_unstable();
        keys.dedup();
        Err(SourceError::api(format!(
            "plugin alias `{id_or_alias}` is ambiguous; use a plugin instance id or a PluginKey. candidates: {}",
            keys.join(", ")
        )))
    }

    /// Resolve a needle to the canonical plugin id when registered.
    #[must_use]
    pub fn resolve_id(&self, id_or_alias: &str) -> Option<String> {
        self.get(id_or_alias).map(|s| s.id().to_string())
    }

    /// All registered sources in stable plugin order.
    #[must_use]
    pub fn all(&self) -> Vec<Arc<dyn ContentSource>> {
        let mut sources: Vec<_> = self.sources.values().cloned().collect();
        sources.sort_by_key(|s| {
            (
                s.sort_key(),
                s.id().to_string(),
                s.plugin_instance_id().unwrap_or("").to_string(),
            )
        });
        sources
    }

    /// One routed source per registered plugin key, in stable plugin order.
    ///
    /// Accounts belong to the plugin, so a scan that visited every instance
    /// of one key would read and write the same rows twice. Bare-key routing
    /// picks the instance; a pinned job goes through [`Self::route`].
    #[must_use]
    pub fn routed(&self) -> Vec<Arc<dyn ContentSource>> {
        let mut seen = std::collections::HashSet::new();
        self.all()
            .into_iter()
            .filter_map(|source| {
                let key = source.plugin_key().to_string();
                if !seen.insert(key.clone()) {
                    return None;
                }
                self.route(&key, None)
            })
            .collect()
    }

    /// Scan every registered plugin once (honoring per-source account filters).
    ///
    /// When `opts.accounts` is non-empty, each source only receives the subset of
    /// account needles that resolve to an account on that source. Sources with no
    /// matching accounts are skipped instead of failing the whole multi-source scan.
    /// [`ScanOptions::cancel`] is checked between sources.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn scan_all(&self, library: &LibraryStore, opts: ScanOptions) -> Result<ScanSummary> {
        self.scan_sources(library, self.routed(), opts).await
    }

    /// Scan one registered source (a job pinned to a plugin instance).
    ///
    /// Account filters apply as in [`Self::scan_all`].
    ///
    /// # Errors
    ///
    /// Returns an error when the scan fails or no account matches.
    pub async fn scan_one(
        &self,
        library: &LibraryStore,
        source: Arc<dyn ContentSource>,
        opts: ScanOptions,
    ) -> Result<ScanSummary> {
        self.scan_sources(library, vec![source], opts).await
    }

    /// The accounts a scan with `opts` reads: of `source`, or of every
    /// plugin as [`Self::scan_all`] visits them.
    ///
    /// Best effort: a store whose accounts cannot be listed is left out,
    /// which is logged.
    ///
    /// # Returns
    ///
    /// `(plugin_key, account_id)` of each account.
    pub async fn accounts_scanned(
        &self,
        library: &LibraryStore,
        source: Option<&Arc<dyn ContentSource>>,
        opts: &ScanOptions,
    ) -> Vec<(String, String)> {
        let sources = source.map_or_else(|| self.routed(), |source| vec![Arc::clone(source)]);
        let mut accounts = Vec::new();
        for source in sources {
            let scope = crate::traits::source_scope(library, source.as_ref());
            accounts.extend(
                scanned_accounts(source.as_ref(), &scope, opts)
                    .await
                    .into_iter()
                    .map(|account| (source.plugin_key().to_owned(), account.account_id)),
            );
        }
        accounts
    }

    /// Scans `sources` in order, merging their summaries.
    async fn scan_sources(
        &self,
        library: &LibraryStore,
        sources: Vec<Arc<dyn ContentSource>>,
        opts: ScanOptions,
    ) -> Result<ScanSummary> {
        let mut total = ScanSummary::default();
        let mut any = false;
        for source in sources {
            if opts.is_cancelled() {
                return Err(crate::SourceError::Other(anyhow::anyhow!("cancelled")));
            }
            let scope = crate::traits::source_scope(library, source.as_ref());
            let source_opts =
                match filter_scan_opts_for_source(source.as_ref(), &scope, &opts).await {
                    Ok(Some(o)) => o,
                    Ok(None) => {
                        tracing::debug!(
                            source = %source.id(),
                            "skipping source — no matching accounts in filter"
                        );
                        continue;
                    }
                    Err(err) => return Err(err),
                };
            sync_wanted_before_scan(library, source.as_ref(), &scope, &source_opts).await;
            match source.scan(&scope, source_opts.clone()).await {
                Ok(summary) => {
                    any = true;
                    total.merge(&summary);
                    sync_personal_after_scan(library, source.as_ref(), &scope, &source_opts).await;
                }
                Err(SourceError::NoAccounts(msg)) => {
                    tracing::debug!(
                        source = %source.id(),
                        %msg,
                        "skipping source with no accounts"
                    );
                }
                Err(err) => return Err(err),
            }
        }
        if !any && total.accounts == 0 {
            return Err(SourceError::no_accounts(
                "no accounts configured — connect a store in the Bookclerk Accounts UI",
            ));
        }
        Ok(total)
    }
}

/// The accounts of `source` a scan with `opts` reads: the named ones, or
/// every scan-enabled one. None when they cannot be listed, which is
/// logged.
async fn scanned_accounts(
    source: &dyn ContentSource,
    scope: &SourceScope,
    opts: &ScanOptions,
) -> Vec<SourceAccount> {
    let accounts = match source.list_accounts(scope).await {
        Ok(accounts) => accounts,
        Err(err) => {
            tracing::warn!(source = %source.id(), error = %err, "the accounts a scan reads could not be listed");
            return Vec::new();
        }
    };
    accounts
        .into_iter()
        .filter(|account| {
            if opts.accounts.is_empty() {
                account.scan_enabled
            } else {
                account_needle_matches_one(&opts.accounts, account, opts.account_match)
            }
        })
        .collect()
}

/// Puts the want-to-read list of each account about to be scanned for the
/// first time on its patron's wishlist, before the library arrives
/// ([`crate::sync_first_wanted_titles`]).
///
/// Best effort: a failure is logged, and the sync after the scan tries
/// again.
async fn sync_wanted_before_scan(
    library: &LibraryStore,
    source: &dyn ContentSource,
    scope: &SourceScope,
    opts: &ScanOptions,
) {
    if !source.personal_state_support().wanted_titles || opts.is_cancelled() {
        return;
    }
    for account in scanned_accounts(source, scope, opts).await {
        if opts.is_cancelled() {
            return;
        }
        match crate::sync_first_wanted_titles(library, source, scope, &account.account_id).await {
            Ok(summary) => tracing::info!(
                source = %source.id(),
                wished = summary.wished,
                skipped = summary.skipped.unwrap_or(""),
                "wishlist sync before the first scan finished"
            ),
            Err(err) => tracing::warn!(
                source = %source.id(),
                error = %err,
                "wishlist sync before the first scan failed"
            ),
        }
    }
}

/// Syncs the patron state of the accounts a scan just read, for a store
/// that declares personal-state fields (`docs/adr/store-personal-state.md`).
///
/// Best effort: a failure is logged and recorded on the account's sync
/// row, and never fails the scan.
async fn sync_personal_after_scan(
    library: &LibraryStore,
    source: &dyn ContentSource,
    scope: &SourceScope,
    opts: &ScanOptions,
) {
    if !source.personal_state_support().any() || opts.is_cancelled() {
        return;
    }
    for account in scanned_accounts(source, scope, opts).await {
        if opts.is_cancelled() {
            return;
        }
        match crate::sync_personal_state(library, source, scope, &account.account_id, None).await {
            Ok(summary) => tracing::info!(
                source = %source.id(),
                titles = summary.titles,
                pulled = summary.pulled,
                pushed = summary.pushed,
                wished = summary.wished,
                refused = summary.refused,
                failed = summary.failed,
                skipped = summary.skipped.unwrap_or(""),
                "personal-state sync after scan finished"
            ),
            Err(err) => tracing::warn!(
                source = %source.id(),
                error = %err,
                "personal-state sync after scan failed"
            ),
        }
    }
}

/// True when one of `needles` picks `account` the way `how` says.
fn account_needle_matches_one(
    needles: &[String],
    account: &SourceAccount,
    how: AccountMatch,
) -> bool {
    needles
        .iter()
        .any(|needle| how.matches(needle, &account.account_id, account.label.as_deref()))
}

/// Returns `None` when an explicit account filter matches nothing on this source.
async fn filter_scan_opts_for_source(
    source: &dyn ContentSource,
    scope: &SourceScope,
    opts: &ScanOptions,
) -> Result<Option<ScanOptions>> {
    if opts.accounts.is_empty() {
        return Ok(Some(opts.clone()));
    }
    let accounts = source.list_accounts(scope).await?;
    let filtered: Vec<String> = opts
        .accounts
        .iter()
        .filter(|needle| account_needle_matches(needle, &accounts, opts.account_match))
        .cloned()
        .collect();
    if filtered.is_empty() {
        return Ok(None);
    }
    let mut out = opts.clone();
    out.accounts = filtered;
    Ok(Some(out))
}

/// Instance id when the reconciler deployed this source, otherwise its plugin key.
fn registry_address(source: &dyn ContentSource) -> &str {
    match source.plugin_instance_id() {
        Some(id) if !id.is_empty() => id,
        _ => source.plugin_key(),
    }
}

/// True when `needle` picks one of `accounts` the way `how` says.
fn account_needle_matches(needle: &str, accounts: &[SourceAccount], how: AccountMatch) -> bool {
    accounts
        .iter()
        .any(|a| how.matches(needle, &a.account_id, a.label.as_deref()))
}

#[cfg(test)]
#[allow(clippy::unimplemented)] // Lookup stubs never reach these methods.
mod tests {
    use std::sync::Arc;

    use async_trait::async_trait;

    use super::{account_needle_matches, SourceRegistry};
    use crate::traits::{ContentSource, PortalAuthMode};
    use crate::Result;
    use crate::SourceAccount;
    use crate::SourceBrand;

    const BRAND: SourceBrand = SourceBrand {
        id: "stub",
        name: "Stub",
        bg: "#000000",
        fg: "#ffffff",
        accent: "#111111",
        icon_url: "https://example.invalid/icon",
    };

    struct Stub {
        id: &'static str,
        key: &'static str,
        instance: Option<&'static str>,
        aliases: &'static [&'static str],
    }

    #[async_trait]
    impl ContentSource for Stub {
        fn id(&self) -> &str {
            self.id
        }

        fn plugin_key(&self) -> &str {
            self.key
        }

        fn plugin_instance_id(&self) -> Option<&str> {
            self.instance
        }

        fn aliases(&self) -> &'static [&'static str] {
            self.aliases
        }

        fn portal_auth_mode(&self) -> PortalAuthMode {
            PortalAuthMode::Password
        }

        fn portal_brand(&self) -> SourceBrand {
            BRAND
        }

        async fn login(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _opts: crate::LoginOptions,
        ) -> Result<crate::SourceAccount> {
            unimplemented!("lookup stub")
        }

        async fn list_accounts(
            &self,
            _scope: &bookclerk_library::SourceScope,
        ) -> Result<Vec<crate::SourceAccount>> {
            unimplemented!("lookup stub")
        }

        async fn scan(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _opts: crate::ScanOptions,
        ) -> Result<crate::ScanSummary> {
            unimplemented!("lookup stub")
        }

        async fn fetch_title(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _account_id: &str,
            _title_id: &str,
            _opts: &crate::FetchOptions,
        ) -> Result<crate::SourceFetch> {
            unimplemented!("lookup stub")
        }
    }

    fn stub(
        id: &'static str,
        key: &'static str,
        instance: Option<&'static str>,
        aliases: &'static [&'static str],
    ) -> Arc<dyn ContentSource> {
        Arc::new(Stub {
            id,
            key,
            instance,
            aliases,
        })
    }

    struct Counting {
        id: &'static str,
        key: &'static str,
        instance: Option<&'static str>,
        scans: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    #[async_trait]
    impl ContentSource for Counting {
        fn id(&self) -> &str {
            self.id
        }

        fn plugin_key(&self) -> &str {
            self.key
        }

        fn plugin_instance_id(&self) -> Option<&str> {
            self.instance
        }

        fn aliases(&self) -> &'static [&'static str] {
            &[]
        }

        fn portal_auth_mode(&self) -> PortalAuthMode {
            PortalAuthMode::Password
        }

        fn portal_brand(&self) -> SourceBrand {
            BRAND
        }

        async fn login(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _opts: crate::LoginOptions,
        ) -> Result<crate::SourceAccount> {
            unimplemented!("scan stub")
        }

        async fn list_accounts(
            &self,
            _scope: &bookclerk_library::SourceScope,
        ) -> Result<Vec<crate::SourceAccount>> {
            Ok(Vec::new())
        }

        async fn scan(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _opts: crate::ScanOptions,
        ) -> Result<crate::ScanSummary> {
            self.scans.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(crate::ScanSummary {
                accounts: 1,
                ..crate::ScanSummary::default()
            })
        }

        async fn fetch_title(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _account_id: &str,
            _title_id: &str,
            _opts: &crate::FetchOptions,
        ) -> Result<crate::SourceFetch> {
            unimplemented!("scan stub")
        }
    }

    fn counting(
        id: &'static str,
        key: &'static str,
        instance: Option<&'static str>,
        scans: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ) -> Arc<dyn ContentSource> {
        Arc::new(Counting {
            id,
            key,
            instance,
            scans,
        })
    }

    #[tokio::test]
    async fn sources_declare_no_isbn_detail_lookup_by_default() {
        let source = stub("plain", "plain", None, &[]);
        assert!(!source.answers_catalog_detail_by_isbn());
        assert!(!source.answers_catalog_detail_by_product_id());
        assert!(source
            .catalog_detail_by_isbn("9780000000001")
            .await
            .unwrap()
            .is_none());
    }

    #[test]
    fn legacy_key_and_alias_resolve_a_single_source() {
        let mut registry = SourceRegistry::new();
        registry.register(stub("graphicaudio", "local/graphicaudio", None, &["ga"]));
        assert_eq!(
            registry.get("local/graphicaudio").unwrap().id(),
            "graphicaudio"
        );
        assert_eq!(
            registry.get("GA").unwrap().plugin_key(),
            "local/graphicaudio"
        );
    }

    #[test]
    fn two_instances_of_one_key_route_to_the_default_then_the_pin() {
        let mut registry = SourceRegistry::new();
        registry.register(stub(
            "graphicaudio",
            "local/graphicaudio",
            Some("instance-a"),
            &["ga"],
        ));
        registry.register(stub(
            "graphicaudio",
            "local/graphicaudio",
            Some("instance-b"),
            &["ga"],
        ));
        assert_eq!(
            registry.get("instance-a").unwrap().plugin_instance_id(),
            Some("instance-a")
        );
        assert_eq!(
            registry.get("instance-b").unwrap().plugin_instance_id(),
            Some("instance-b")
        );
        // No default recorded: the lowest instance id wins, deterministically.
        assert_eq!(
            registry
                .get("local/graphicaudio")
                .unwrap()
                .plugin_instance_id(),
            Some("instance-a")
        );
        registry.set_default_instance("local/graphicaudio", "instance-b");
        for needle in ["local/graphicaudio", "graphicaudio", "ga", "GA"] {
            assert_eq!(
                registry.get(needle).unwrap().plugin_instance_id(),
                Some("instance-b"),
                "{needle}"
            );
        }
        // A pinned instance overrides the default; a pin for an unknown or
        // foreign instance does not fall back.
        assert_eq!(
            registry
                .route("graphicaudio", Some("instance-a"))
                .unwrap()
                .plugin_instance_id(),
            Some("instance-a")
        );
        assert!(registry.route("graphicaudio", Some("instance-z")).is_none());
        let err = match registry.require_routed("graphicaudio", Some("instance-z")) {
            Err(err) => err.to_string(),
            Ok(_) => panic!("unknown pin must not resolve"),
        };
        assert!(err.contains("instance-z"), "{err}");
        assert_eq!(registry.routed().len(), 1);

        registry.register(stub(
            "replaced",
            "local/graphicaudio",
            Some("instance-a"),
            &[],
        ));
        assert_eq!(registry.get("instance-a").unwrap().id(), "replaced");
        assert_eq!(
            registry.get("instance-b").unwrap().plugin_instance_id(),
            Some("instance-b")
        );
    }

    #[test]
    fn an_alias_claimed_by_two_plugins_fails_closed() {
        let mut registry = SourceRegistry::new();
        registry.register(stub(
            "audible",
            "platform:bookclerk/audible",
            Some("instance-real"),
            &[],
        ));
        registry.register(stub(
            "audible",
            "path:/tmp/lookalike#audible",
            Some("instance-twin"),
            &[],
        ));
        registry.set_default_instance("platform:bookclerk/audible", "instance-real");
        assert!(registry.get("audible").is_none(), "alias spans two keys");
        let err = match registry.require("audible") {
            Err(err) => err.to_string(),
            Ok(_) => panic!("ambiguous alias must not resolve"),
        };
        assert!(err.contains("ambiguous"), "{err}");
        assert!(err.contains("platform:bookclerk/audible"), "{err}");
        assert!(err.contains("path:/tmp/lookalike#audible"), "{err}");
        // The key and the instance id still resolve each plugin exactly.
        assert_eq!(
            registry
                .get("platform:bookclerk/audible")
                .unwrap()
                .plugin_instance_id(),
            Some("instance-real")
        );
        assert_eq!(
            registry.get("instance-twin").unwrap().plugin_key(),
            "path:/tmp/lookalike#audible"
        );
        assert_eq!(
            registry
                .route("audible", Some("instance-twin"))
                .unwrap()
                .plugin_key(),
            "path:/tmp/lookalike#audible",
            "a pin names one instance unambiguously"
        );
        assert_eq!(registry.routed().len(), 2, "scan_all still visits both");
    }

    #[tokio::test]
    async fn scan_all_visits_each_plugin_once_through_the_routed_instance() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        let db = bookclerk_plugin_database_sqlite::open_memory()
            .await
            .expect("sqlite");
        bookclerk_library::apply_host_schema(&db)
            .await
            .expect("schema");
        let store = bookclerk_library::LibraryStore::from_connection(db);
        let audible = Arc::new(AtomicUsize::new(0));
        let instance_a = Arc::new(AtomicUsize::new(0));
        let instance_b = Arc::new(AtomicUsize::new(0));
        let mut registry = SourceRegistry::new();
        registry.register(counting(
            "audible",
            "local/audible",
            None,
            Arc::clone(&audible),
        ));
        registry.register(counting(
            "graphicaudio",
            "local/graphicaudio",
            Some("instance-a"),
            Arc::clone(&instance_a),
        ));
        registry.register(counting(
            "graphicaudio",
            "local/graphicaudio",
            Some("instance-b"),
            Arc::clone(&instance_b),
        ));
        registry.set_default_instance("local/graphicaudio", "instance-b");
        let summary = registry
            .scan_all(&store, crate::ScanOptions::default())
            .await
            .expect("scan");
        assert_eq!(audible.load(Ordering::SeqCst), 1);
        assert_eq!(instance_a.load(Ordering::SeqCst), 0, "not the default");
        assert_eq!(instance_b.load(Ordering::SeqCst), 1, "the default instance");
        assert!(summary.warnings.is_empty(), "{:?}", summary.warnings);
        assert_eq!(summary.accounts, 2);
    }

    #[test]
    fn account_needle_matches_id_and_label() {
        let accounts = vec![SourceAccount {
            account_id: "libro-user@example.com".into(),
            source: "libro".into(),
            marketplace: "us".into(),
            label: Some("Libro Main".into()),
            scan_enabled: true,
        }];
        let loose = crate::AccountMatch::IdOrLabel;
        assert!(account_needle_matches(
            "libro-user@example.com",
            &accounts,
            loose
        ));
        assert!(account_needle_matches("LIBRO MAIN", &accounts, loose));
        assert!(!account_needle_matches("audible-only", &accounts, loose));
        // An exact name matches the id alone, never the label.
        let exact = crate::AccountMatch::ExactId;
        assert!(account_needle_matches(
            "libro-user@example.com",
            &accounts,
            exact
        ));
        assert!(!account_needle_matches("Libro Main", &accounts, exact));
        assert!(!account_needle_matches(
            "LIBRO-USER@example.com",
            &accounts,
            exact
        ));
    }
}
