//! Host-served `ACTIVITY` and `PATRONS` bindings: what patrons did with
//! books, and who they are.
//!
//! The operator's approved scopes alone decide what a call may do. Each
//! call names the scope it needs (`activity.wishlist:write`), and one the
//! operator turned down is `forbidden`, whatever `plugin.toml` asks for.
//! A plugin may act for any active patron, within what that patron could do
//! alone: the library judges the patron's own access. Every change records
//! the plugin, so the patron can see who made it.
//!
//! Calls are counted before any work, per session
//! ([`ACTIVITY_CALLS_PER_MINUTE`], [`PATRON_CALLS_PER_MINUTE`]).

use std::collections::BTreeSet;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use bookclerk_library::{LibraryStore, RedeemedLinkCode};
use bookclerk_plugin_abi::activity::{
    check_activity_page, check_activity_query, check_external_id, check_patron_link,
    check_patron_list, check_patron_page, check_redeem_code, ActivityArea,
};
use bookclerk_plugin_abi::{
    Activity, ActivityChanged, ActivityEdit, ActivityPage, ActivityQuery, PatronLinkParams,
    PatronLinkUrl, PatronListParams, PatronPage, Patrons, PluginError, RedeemCodeParams,
    ACTIVITY_CALLS_PER_MINUTE, PATRON_CALLS_PER_MINUTE,
};

use crate::call_window::{CallWindow, MeteredBinding};

/// Plugin ABI result (the wire error the guest receives).
type Result<T> = std::result::Result<T, PluginError>;

/// Consent scope for listing the patrons by name.
const PATRONS_READ: &str = "patrons:read";

/// Consent scope for linking outside accounts to patrons, and for using up
/// link codes.
const PATRONS_WRITE: &str = "patrons:write";

/// The page of the web app that asks a patron to confirm a link. The token
/// follows as the address's fragment, which browsers never send, so it
/// reaches neither this server's log nor a proxy's.
pub const PATRON_LINK_PATH: &str = "/connected-services/approve";

/// The origin (`http://host[:port]`, no trailing slash) patrons open the web
/// app on; `None` until the daemon knows one.
static WEB_APP_ORIGIN: RwLock<Option<String>> = RwLock::new(None);

/// Sets the origin `env.PATRONS.linkUrl` builds its addresses on.
///
/// # Arguments
///
/// * `origin` - Scheme, host and port; `None` or blank when the library has
///   no public origin, which makes `linkUrl` answer `unavailable`.
pub fn set_web_app_origin(origin: Option<&str>) {
    let origin = origin
        .map(|origin| origin.trim().trim_end_matches('/').to_owned())
        .filter(|origin| !origin.is_empty());
    match WEB_APP_ORIGIN.write() {
        Ok(mut slot) => *slot = origin,
        Err(poisoned) => *poisoned.into_inner() = origin,
    }
}

/// The origin set by [`set_web_app_origin`].
fn web_app_origin() -> Option<String> {
    match WEB_APP_ORIGIN.read() {
        Ok(slot) => slot.clone(),
        Err(poisoned) => poisoned.into_inner().clone(),
    }
}

/// What one session's `ACTIVITY` and `PATRONS` bindings work with.
#[derive(Clone)]
pub(crate) struct HostActivity {
    /// The library asked and changed.
    store: LibraryStore,
    /// Canonical plugin key: who changes are recorded for, and whose links
    /// are listed.
    plugin_key: Arc<str>,
    /// The approved consent scopes, by name.
    scopes: Arc<BTreeSet<String>>,
    /// Budget of `ACTIVITY` calls, shared by every open of the session (and by
    /// every session of the plugin, see [`Self::sharing_calls`]).
    activity_calls: CallWindow,
    /// Budget of `PATRONS` calls, shared by every open of the session (and by
    /// every session of the plugin, see [`Self::sharing_calls`]).
    patron_calls: CallWindow,
}

impl HostActivity {
    /// Builds the hook for a session.
    ///
    /// # Arguments
    ///
    /// * `store` - The library.
    /// * `plugin_key` - Canonical plugin key.
    /// * `scopes` - The approved consent scopes, by name.
    pub(crate) fn new(store: LibraryStore, plugin_key: &str, scopes: &[String]) -> Self {
        let per_minute = |calls: u32| usize::try_from(calls).unwrap_or(usize::MAX);
        Self {
            store,
            plugin_key: plugin_key.into(),
            scopes: Arc::new(scopes.iter().cloned().collect()),
            activity_calls: CallWindow::new(per_minute(ACTIVITY_CALLS_PER_MINUTE)),
            patron_calls: CallWindow::new(per_minute(PATRON_CALLS_PER_MINUTE)),
        }
    }

    /// Counts the calls with every other session of the plugin on this
    /// computer, so opening more sessions asks no more.
    pub(crate) fn sharing_calls(mut self) -> Self {
        let per_minute = |calls: u32| usize::try_from(calls).unwrap_or(usize::MAX);
        let key = &self.plugin_key;
        self.activity_calls = CallWindow::of_plugin(
            key,
            MeteredBinding::Activity,
            per_minute(ACTIVITY_CALLS_PER_MINUTE),
        );
        self.patron_calls = CallWindow::of_plugin(
            key,
            MeteredBinding::Patrons,
            per_minute(PATRON_CALLS_PER_MINUTE),
        );
        self
    }

    /// The `ACTIVITY` binding, when any of its scopes is approved.
    pub(crate) fn activity(&self) -> Option<Arc<dyn Activity>> {
        ActivityArea::ALL
            .iter()
            .any(|area| {
                self.scopes.contains(&area.read_scope())
                    || self.scopes.contains(&area.write_scope())
            })
            .then(|| Arc::new(self.clone()) as Arc<dyn Activity>)
    }

    /// The `PATRONS` binding, when any of its scopes is approved.
    pub(crate) fn patrons(&self) -> Option<Arc<dyn Patrons>> {
        (self.scopes.contains(PATRONS_READ) || self.scopes.contains(PATRONS_WRITE))
            .then(|| Arc::new(self.clone()) as Arc<dyn Patrons>)
    }

    /// Requires an approved scope.
    ///
    /// # Errors
    ///
    /// `forbidden`, naming the scope.
    fn require(&self, scope: &str) -> Result<()> {
        if self.scopes.contains(scope) {
            Ok(())
        } else {
            Err(PluginError::forbidden(format!(
                "an Administrator has not approved `{scope}` for this plugin"
            )))
        }
    }

    /// Counts one call against `window`.
    ///
    /// # Errors
    ///
    /// `rate_limited` when the minute is spent.
    fn admit(window: &CallWindow, binding: &str, per_minute: u32) -> Result<()> {
        if window.admit() {
            Ok(())
        } else {
            Err(PluginError::rate_limited(
                format!("at most {per_minute} {binding} calls a minute"),
                None,
            ))
        }
    }

    /// Counts one `PATRONS` call and requires its scope.
    ///
    /// # Errors
    ///
    /// `rate_limited` or `forbidden`.
    fn admit_patrons(&self, scope: &str) -> Result<()> {
        Self::admit(&self.patron_calls, "env.PATRONS", PATRON_CALLS_PER_MINUTE)?;
        self.require(scope)
    }
}

/// The answer to a plugin for a failed read or write of its own links, whose
/// cause is only logged.
fn unavailable(err: &bookclerk_library::LibraryError) -> PluginError {
    tracing::warn!(error = %err, "a patron link call failed in the library");
    PluginError::unavailable("the library could not be read or written; try again")
}

#[async_trait(?Send)]
impl Activity for HostActivity {
    async fn list(&self, query: ActivityQuery) -> Result<ActivityPage> {
        Self::admit(
            &self.activity_calls,
            "env.ACTIVITY",
            ACTIVITY_CALLS_PER_MINUTE,
        )?;
        let checked = check_activity_query(&query)?;
        let area = ActivityArea::of_kind(checked.kind);
        self.require(&area.read_scope())?;
        if checked.patron.is_some() {
            self.require(&area.identity_scope())?;
        }
        let identity = self.scopes.contains(&area.identity_scope());
        let page = self.store.list_patron_activity(&checked, identity).await?;
        check_activity_page(&page, &checked, identity)?;
        Ok(page)
    }

    async fn change(&self, edit: ActivityEdit) -> Result<ActivityChanged> {
        Self::admit(
            &self.activity_calls,
            "env.ACTIVITY",
            ACTIVITY_CALLS_PER_MINUTE,
        )?;
        self.require(&ActivityArea::of_change(&edit.change).write_scope())?;
        self.store
            .change_patron_activity(&self.plugin_key, &edit)
            .await
    }
}

#[async_trait(?Send)]
impl Patrons for HostActivity {
    async fn list(&self, params: PatronListParams) -> Result<PatronPage> {
        self.admit_patrons(PATRONS_READ)?;
        let (after, limit) = check_patron_list(&params)?;
        let page = self.store.list_patrons(after, limit).await?;
        check_patron_page(&page, limit)?;
        Ok(page)
    }

    async fn link_url(&self, params: PatronLinkParams) -> Result<PatronLinkUrl> {
        self.admit_patrons(PATRONS_WRITE)?;
        check_patron_link(&params)?;
        let origin = web_app_origin().ok_or_else(|| {
            PluginError::unavailable(
                "the library has no public address yet; an Administrator sets \
                 integrations.public_origin",
            )
        })?;
        let link = self
            .store
            .new_patron_link(&self.plugin_key, &params.external_id, &params.label)
            .await
            .map_err(|err| unavailable(&err))?;
        Ok(PatronLinkUrl {
            url: format!("{origin}{PATRON_LINK_PATH}#{}", link.token.expose()),
            expires_at_unix_ms: u64::try_from(link.expires_at_ms).unwrap_or(0),
        })
    }

    async fn linked(&self, external_id: String) -> Result<Option<String>> {
        self.admit_patrons(PATRONS_WRITE)?;
        check_external_id(&external_id)?;
        let patron = self
            .store
            .linked_patron(&self.plugin_key, &external_id)
            .await?;
        Ok(patron.map(|id| id.to_string()))
    }

    async fn unlink(&self, external_id: String) -> Result<()> {
        self.admit_patrons(PATRONS_WRITE)?;
        check_external_id(&external_id)?;
        self.store
            .remove_patron_link(&self.plugin_key, &external_id, None)
            .await
            .map_err(|err| unavailable(&err))?;
        Ok(())
    }

    async fn redeem_code(&self, params: RedeemCodeParams) -> Result<Option<String>> {
        self.admit_patrons(PATRONS_WRITE)?;
        let checked = check_redeem_code(&params)?;
        let redeemed = self
            .store
            .redeem_link_code(&self.plugin_key, &checked)
            .await
            .map_err(|err| unavailable(&err))?;
        match redeemed {
            Some(RedeemedLinkCode::Patron(id)) => Ok(Some(id.to_string())),
            Some(RedeemedLinkCode::Library) => Ok(None),
            None => Err(PluginError::not_found("no such link code")),
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
#[path = "activity_binding_tests.rs"]
mod tests;
