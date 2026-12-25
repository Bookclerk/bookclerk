//! `[bindings]`: what a plugin looks up and changes for patrons through its
//! `ACTIVITY` and `PATRONS` bindings, and why
//! (`docs/adr/plugin-activity-bindings.md`).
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
    /// What patrons do with books, through `env.ACTIVITY`.
    #[serde(default, skip_serializing_if = "ActivityBindings::is_default")]
    pub activity: ActivityBindings,
    /// Who the patrons are, through `env.PATRONS`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patrons: Option<PatronsBinding>,
}

/// `[bindings.activity.*]`: one row for each part of `env.ACTIVITY` the
/// plugin calls.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActivityBindings {
    /// Wishes, through `env.ACTIVITY.wishlist`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wishlist: Option<ActivityBinding>,
    /// Followed series, authors and narrators, through `env.ACTIVITY.follows`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follows: Option<ActivityBinding>,
    /// Progress and reading status, through `env.ACTIVITY.progress`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<ActivityBinding>,
    /// Ratings, through `env.ACTIVITY.ratings`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ratings: Option<ActivityBinding>,
    /// Reviews, through `env.ACTIVITY.reviews`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviews: Option<ActivityBinding>,
}

/// One `[bindings.activity.<part>]` row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActivityBinding {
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
    /// Whether a lookup asks to learn which patron each entry belongs to;
    /// only with `read`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<IdentityRequest>,
}

/// The `[bindings.patrons]` row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatronsBinding {
    /// What the plugin does: `read` lists the patrons by name, `write` links
    /// its outside accounts to patrons who confirm it.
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

impl ActivityBindings {
    /// Whether no row is there, so the table is left out when written.
    #[must_use]
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }

    /// Every row there is, with its key and what it is about.
    fn rows(&self) -> impl Iterator<Item = (&'static str, ScopeArea, &ActivityBinding)> {
        [
            ("wishlist", ScopeArea::ActivityWishlist, &self.wishlist),
            ("follows", ScopeArea::ActivityFollows, &self.follows),
            ("progress", ScopeArea::ActivityProgress, &self.progress),
            ("ratings", ScopeArea::ActivityRatings, &self.ratings),
            ("reviews", ScopeArea::ActivityReviews, &self.reviews),
        ]
        .into_iter()
        .filter_map(|(key, area, row)| Some((key, area, row.as_ref()?)))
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

    /// The scopes the rows ask for, in manifest order.
    pub(crate) fn requests(&self) -> Vec<BindingRequest<'_>> {
        let mut requests = Vec::new();
        for (_, area, row) in self.activity.rows() {
            for access in &row.access {
                requests.push(BindingRequest {
                    scope: Scope::of_binding(area.clone(), *access),
                    required: row.required,
                    reason: row.reason.as_ref(),
                });
            }
            if let (Some(identity), Some(scope)) = (&row.identity, Scope::read_identity(area)) {
                requests.push(BindingRequest {
                    scope,
                    required: identity.required,
                    reason: identity.reason.as_ref(),
                });
            }
        }
        if let Some(row) = &self.patrons {
            for access in &row.access {
                requests.push(BindingRequest {
                    scope: Scope::of_binding(ScopeArea::Patrons, *access),
                    required: row.required,
                    reason: row.reason.as_ref(),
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
    /// twice, a required row without a reason, an invalid reason, and
    /// `identity` on a row that looks nothing up.
    pub(crate) fn validate(&self) -> Result<()> {
        for (key, _, row) in self.activity.rows() {
            let field = format!("plugin.toml: bindings.activity.{key}");
            validate_access(&field, &row.access)?;
            validate_scope_reason(&field, row.required, row.reason.as_deref())?;
            if let Some(identity) = &row.identity {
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
        if let Some(row) = &self.patrons {
            let field = "plugin.toml: bindings.patrons";
            validate_access(field, &row.access)?;
            validate_scope_reason(field, row.required, row.reason.as_deref())?;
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
