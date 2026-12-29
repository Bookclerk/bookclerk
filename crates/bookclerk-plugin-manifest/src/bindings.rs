//! `[bindings]`: what a plugin looks up and changes through its `LIBRARY`,
//! `ACTIVITY`, `DISCOVER` and `PATRONS` bindings, and why
//! (`docs/adr/plugin-activity-bindings.md`,
//! `docs/adr/plugin-library-bindings.md`).
//!
//! Each row names one part of a binding, and asks for the consent scope of
//! the same name: `[bindings.activity.wishlist]` with `access = ["write"]`
//! asks for `activity.wishlist:write`. `bookclerk-plugin check` compares the
//! rows with the calls it finds in the plugin's sources.

use serde::{Deserialize, Serialize};

use crate::scope::{IdentityRequest, Scope, ScopeAccess, ScopeArea};
use crate::types::validate_scope_reason;
use crate::{Error, Result};

/// `[bindings]` of `plugin.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BindingsManifest {
    /// The library's books, through `env.LIBRARY`.
    #[serde(default, skip_serializing_if = "LibraryBindings::is_default")]
    pub library: LibraryBindings,
    /// What patrons do with books, through `env.ACTIVITY`.
    #[serde(default, skip_serializing_if = "ActivityBindings::is_default")]
    pub activity: ActivityBindings,
    /// What the stores have and the library recommends, through
    /// `env.DISCOVER`.
    #[serde(default, skip_serializing_if = "DiscoverBindings::is_default")]
    pub discover: DiscoverBindings,
    /// Who the patrons are, through `env.PATRONS`: `read` lists them by name,
    /// `write` links the plugin's outside accounts to patrons who confirm it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patrons: Option<BindingRow>,
}

/// `[bindings.library.*]`: one row for each part of `env.LIBRARY` the plugin
/// calls.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LibraryBindings {
    /// The books and their details, through `env.LIBRARY.books`; `read` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub books: Option<BindingRow>,
    /// Downloads: `read` lists them, `write` asks for one, through
    /// `env.LIBRARY.downloads`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub downloads: Option<BindingRow>,
    /// Which accounts, branches and patrons have a book, through
    /// `env.LIBRARY.holdings`; `read` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holdings: Option<IdentityBindingRow>,
    /// What the stored audio sounds like, through
    /// `env.LIBRARY.fingerprints`; `read` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprints: Option<BindingRow>,
    /// What the stores say about the editions held, through
    /// `env.LIBRARY.listings`; `read` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listings: Option<BindingRow>,
}

/// `[bindings.activity.*]`: one row for each part of `env.ACTIVITY` the
/// plugin calls.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActivityBindings {
    /// Wishes, through `env.ACTIVITY.wishlist`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wishlist: Option<IdentityBindingRow>,
    /// Followed series, authors and narrators, through `env.ACTIVITY.follows`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follows: Option<IdentityBindingRow>,
    /// Progress and reading status, through `env.ACTIVITY.progress`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<IdentityBindingRow>,
    /// Ratings, through `env.ACTIVITY.ratings`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ratings: Option<IdentityBindingRow>,
    /// Reviews, through `env.ACTIVITY.reviews`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviews: Option<IdentityBindingRow>,
}

/// `[bindings.discover.*]`: one row for each part of `env.DISCOVER` the
/// plugin calls. All are `read` only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoverBindings {
    /// Books in the connected stores, through `env.DISCOVER.search`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<BindingRow>,
    /// What the library recommends to each patron, through
    /// `env.DISCOVER.shelves`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shelves: Option<BindingRow>,
    /// How well books go with a patron's taste, through
    /// `env.DISCOVER.matches`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matches: Option<BindingRow>,
}

/// One `[bindings]` row for a part whose answers name nobody, or always do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BindingRow {
    /// What the plugin does there: `read` looks it up, `write` changes it.
    pub access: Vec<ScopeAccess>,
    /// Whether the plugin cannot be enabled when an Administrator refuses
    /// any of [`Self::access`]. Needs a [`Self::reason`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub required: bool,
    /// Why the plugin asks, shown on the consent screen: one line of at most
    /// [`crate::MAX_OWN_USER_AGENT_REASON_CHARS`] characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// One `[bindings]` row for a part that can also say who an entry is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdentityBindingRow {
    /// What the plugin does there: `read` looks it up, `write` changes it.
    pub access: Vec<ScopeAccess>,
    /// Whether the plugin cannot be enabled when an Administrator refuses
    /// any of [`Self::access`]. Needs a [`Self::reason`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub required: bool,
    /// Why the plugin asks, shown on the consent screen: one line of at most
    /// [`crate::MAX_OWN_USER_AGENT_REASON_CHARS`] characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Whether a lookup asks to learn who each entry is about; only with
    /// `read`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<IdentityRequest>,
}

impl LibraryBindings {
    /// Whether no row is there, so the table is left out when written.
    #[must_use]
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

impl ActivityBindings {
    /// Whether no row is there, so the table is left out when written.
    #[must_use]
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

impl DiscoverBindings {
    /// Whether no row is there, so the table is left out when written.
    #[must_use]
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

/// One `[bindings]` row, whichever table it is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindingAsk<'a> {
    /// What it is about, which also names the row: `bindings.<area>`.
    pub area: ScopeArea,
    /// What the plugin does there.
    pub access: &'a [ScopeAccess],
    /// Whether the plugin cannot be enabled without it.
    pub required: bool,
    /// Why it asks.
    pub reason: Option<&'a String>,
    /// Whether it also asks who an entry is about.
    pub identity: Option<&'a IdentityRequest>,
}

impl<'a> BindingAsk<'a> {
    /// A row that says nothing of who its entries are about.
    fn plain(area: ScopeArea, row: &'a Option<BindingRow>) -> Option<Self> {
        let row = row.as_ref()?;
        Some(Self {
            area,
            access: &row.access,
            required: row.required,
            reason: row.reason.as_ref(),
            identity: None,
        })
    }

    /// A row that can ask who its entries are about.
    fn with_identity(area: ScopeArea, row: &'a Option<IdentityBindingRow>) -> Option<Self> {
        let row = row.as_ref()?;
        Some(Self {
            area,
            access: &row.access,
            required: row.required,
            reason: row.reason.as_ref(),
            identity: row.identity.as_ref(),
        })
    }
}

/// One scope a `[bindings]` row asks for.
pub(crate) struct BindingRequest<'a> {
    /// The scope.
    pub(crate) scope: Scope,
    /// Whether the plugin cannot be enabled without it.
    pub(crate) required: bool,
    /// Why it asks.
    pub(crate) reason: Option<&'a String>,
}

impl BindingsManifest {
    /// Whether nothing is asked for, so the table is left out when written.
    #[must_use]
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }

    /// Every row there is, in the order the consent screen shows them.
    #[must_use]
    pub fn rows(&self) -> Vec<BindingAsk<'_>> {
        let library = &self.library;
        let activity = &self.activity;
        let discover = &self.discover;
        [
            BindingAsk::plain(ScopeArea::LibraryBooks, &library.books),
            BindingAsk::plain(ScopeArea::LibraryDownloads, &library.downloads),
            BindingAsk::with_identity(ScopeArea::LibraryHoldings, &library.holdings),
            BindingAsk::plain(ScopeArea::LibraryFingerprints, &library.fingerprints),
            BindingAsk::plain(ScopeArea::LibraryListings, &library.listings),
            BindingAsk::with_identity(ScopeArea::ActivityWishlist, &activity.wishlist),
            BindingAsk::with_identity(ScopeArea::ActivityFollows, &activity.follows),
            BindingAsk::with_identity(ScopeArea::ActivityProgress, &activity.progress),
            BindingAsk::with_identity(ScopeArea::ActivityRatings, &activity.ratings),
            BindingAsk::with_identity(ScopeArea::ActivityReviews, &activity.reviews),
            BindingAsk::plain(ScopeArea::DiscoverSearch, &discover.search),
            BindingAsk::plain(ScopeArea::DiscoverShelves, &discover.shelves),
            BindingAsk::plain(ScopeArea::DiscoverMatches, &discover.matches),
            BindingAsk::plain(ScopeArea::Patrons, &self.patrons),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// The scopes the rows ask for, in manifest order.
    pub(crate) fn requests(&self) -> Vec<BindingRequest<'_>> {
        let mut requests = Vec::new();
        for row in self.rows() {
            for access in row.access {
                requests.push(BindingRequest {
                    scope: Scope::of_binding(row.area.clone(), *access),
                    required: row.required,
                    reason: row.reason,
                });
            }
            if let (Some(identity), Some(scope)) = (row.identity, Scope::read_identity(row.area)) {
                requests.push(BindingRequest {
                    scope,
                    required: identity.required,
                    reason: identity.reason.as_ref(),
                });
            }
        }
        requests
    }

    /// Checks the rows.
    ///
    /// # Errors
    ///
    /// Returns an error for a row that asks for nothing or for the same
    /// twice, one that would change what no plugin can, a required row
    /// without a reason, an invalid reason, and `identity` on a row that
    /// looks nothing up.
    pub(crate) fn validate(&self) -> Result<()> {
        for row in self.rows() {
            let field = format!("plugin.toml: bindings.{}", row.area.name());
            validate_access(&field, row.access)?;
            if row.access.contains(&ScopeAccess::Write) && !row.area.is_writable() {
                return Err(Error::message(format!(
                    "{field}.access can only list `read`"
                )));
            }
            validate_scope_reason(&field, row.required, row.reason.map(String::as_str))?;
            if let Some(identity) = row.identity {
                if !row.access.contains(&ScopeAccess::Read) {
                    return Err(Error::message(format!(
                        "{field}.identity is about what `read` looks up, and access does not \
                         list it"
                    )));
                }
                validate_scope_reason(
                    &format!("{field}.identity"),
                    identity.required,
                    identity.reason.as_deref(),
                )?;
            }
        }
        Ok(())
    }
}

/// Checks that `access` lists `read`, `write` or both, each once.
///
/// # Errors
///
/// Returns an error naming `field` when it does not.
fn validate_access(field: &str, access: &[ScopeAccess]) -> Result<()> {
    match access {
        [_] => Ok(()),
        [first, second] if first != second => Ok(()),
        _ => Err(Error::message(format!(
            "{field}.access must list `read`, `write` or both, each once"
        ))),
    }
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    /// A manifest with `rows` added.
    ///
    /// # Errors
    ///
    /// What is wrong with the rows.
    fn parse(rows: &str) -> crate::Result<crate::PluginManifest> {
        crate::parse(&format!(
            "api_version = 3\nid = \"echo\"\nruntime = \"native\"\ncommand = \"./echo\"\n\
             entrypoints = [\"cli\"]\n\
             [capabilities.network]\nmode = \"deny\"\n{rows}"
        ))
    }

    #[test]
    fn rows_ask_for_the_scopes_they_name() {
        let manifest = parse(
            r#"
[bindings.activity.wishlist]
access = ["read", "write"]
required = true
reason = "Adds what you ask for."

[bindings.activity.progress]
access = ["read"]
identity = { required = true, reason = "Finds your account." }

[bindings.patrons]
access = ["write"]

[[events.consumers]]
type = "wishlist_added"
reason = "Announces wishes."
"#,
        )
        .unwrap();
        let requests: Vec<_> = manifest
            .scope_requests()
            .into_iter()
            .map(|r| (r.scope.to_string(), r.required, r.reasons, r.events.len()))
            .collect();
        let row = |scope: &str, required, reasons: &[&str], events| {
            (
                scope.to_owned(),
                required,
                reasons.iter().map(|r| (*r).to_owned()).collect::<Vec<_>>(),
                events,
            )
        };
        assert_eq!(
            requests,
            [
                // One scope covers the event and the lookup.
                row(
                    "activity.wishlist:read",
                    true,
                    &["Announces wishes.", "Adds what you ask for."],
                    1
                ),
                row(
                    "activity.wishlist:write",
                    true,
                    &["Adds what you ask for."],
                    0
                ),
                // Whose it is says nothing without what it is.
                row("activity.progress:read", true, &["Finds your account."], 0),
                row(
                    "activity.progress.identity:read",
                    true,
                    &["Finds your account."],
                    0
                ),
                row("patrons:write", false, &[], 0),
            ]
        );
    }

    #[test]
    fn library_and_discover_rows_ask_for_their_scopes() {
        let manifest = parse(
            r#"
[bindings.discover.matches]
access = ["read"]
[bindings.discover.shelves]
access = ["read"]
[bindings.discover.search]
access = ["read"]
[bindings.library.fingerprints]
access = ["read"]
[bindings.library.listings]
access = ["read"]
[bindings.library.holdings]
access = ["read"]
identity = {}
[bindings.library.downloads]
access = ["read", "write"]
[bindings.library.books]
access = ["read"]
"#,
        )
        .unwrap();
        let scopes: Vec<_> = manifest
            .scope_requests()
            .iter()
            .map(|r| (r.scope.to_string(), r.scope.is_sensitive()))
            .collect();
        assert_eq!(
            scopes,
            [
                ("library.books:read".to_owned(), false),
                ("library.downloads:read".to_owned(), false),
                ("library.downloads:write".to_owned(), false),
                ("library.holdings:read".to_owned(), false),
                ("library.holdings.identity:read".to_owned(), true),
                ("library.fingerprints:read".to_owned(), false),
                ("library.listings:read".to_owned(), false),
                ("discover.search:read".to_owned(), false),
                ("discover.shelves:read".to_owned(), true),
                ("discover.matches:read".to_owned(), true),
            ]
        );
    }

    #[test]
    fn malformed_rows_are_refused() {
        for rows in [
            "[bindings.activity.wishlist]",
            "[bindings.activity.wishlist]\naccess = []",
            "[bindings.activity.wishlist]\naccess = [\"read\", \"read\"]",
            "[bindings.activity.wishlist]\naccess = [\"delete\"]",
            "[bindings.activity.wishlist]\naccess = [\"read\"]\nrequired = true",
            "[bindings.activity.wishlist]\naccess = [\"write\"]\nidentity = {}",
            "[bindings.activity.loans]\naccess = [\"read\"]",
            "[bindings.patrons]\naccess = [\"read\"]\nidentity = {}",
            "[bindings.patrons]\naccess = [\"read\"]\nreason = \"\"",
            "[bindings.library]\naccess = [\"read\"]",
            "[bindings.library.books]\naccess = [\"write\"]",
            "[bindings.library.books]\naccess = [\"read\"]\nidentity = {}",
            "[bindings.library.holdings]\naccess = [\"read\", \"write\"]",
            "[bindings.library.fingerprints]\naccess = [\"write\"]",
            "[bindings.library.listings]\naccess = [\"write\"]",
            "[bindings.library.fingerprints]\naccess = [\"read\"]\nidentity = {}",
            "[bindings.discover.search]\naccess = [\"write\"]",
            "[bindings.discover.shelves]\naccess = [\"read\", \"write\"]",
            "[bindings.discover.matches]\naccess = [\"write\"]",
            "[bindings.discover.matches]\naccess = [\"read\"]\nidentity = {}",
            "[bindings.discover.prices]\naccess = [\"read\"]",
        ] {
            assert!(parse(rows).is_err(), "{rows}");
        }
    }

    #[test]
    fn a_manifest_that_requires_every_row_leaves_no_choice() {
        let all = "required = true\nreason = \"Needed.\"";
        let wishlist = format!("[bindings.activity.wishlist]\naccess = [\"write\"]\n{all}\n");
        assert!(!parse(&wishlist).unwrap().requires_every_scope());
        let both = format!("{wishlist}[bindings.patrons]\naccess = [\"write\"]\n{all}\n");
        assert!(parse(&both).unwrap().requires_every_scope());
        let one = format!("{wishlist}[bindings.patrons]\naccess = [\"write\"]\n");
        assert!(!parse(&one).unwrap().requires_every_scope());
    }
}
