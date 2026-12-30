//! `[[account_permissions]]`: the outside services a storefront may ask a
//! store account's owner to allow (`docs/plugins/manifest.md`).
//!
//! The plugin supplies the wording and the host puts the question: on the
//! Accounts page, the first time a download needs the service. The host
//! knows nothing else about what the permission is for.

use bookclerk_plugin_abi::PermissionKey;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// Most `[[account_permissions]]` rows one plugin may declare.
pub const MAX_ACCOUNT_PERMISSIONS: usize = 8;

/// Longest `title`, in characters.
pub const MAX_ACCOUNT_PERMISSION_TITLE_CHARS: usize = 120;

/// Longest `description`, in characters.
pub const MAX_ACCOUNT_PERMISSION_DESCRIPTION_CHARS: usize = 600;

/// One `[[account_permissions]]` row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountPermissionManifest {
    /// Key the guest names in its errors and reads in
    /// `FetchTitleParams.accountPermissions` ([`PermissionKey`]).
    pub key: String,
    /// What the service is for, shown as the heading of the question and as
    /// the label of the setting afterwards.
    pub title: String,
    /// What the service would be sent and what it could do with it, in plain
    /// words for the account's owner.
    pub description: String,
}

/// Whether `text` is one line of 1 to `max` characters.
///
/// # Arguments
///
/// * `text` - The value as written.
/// * `max` - Longest accepted value, in characters.
fn is_one_line(text: &str, max: usize) -> bool {
    let text = text.trim();
    !text.is_empty() && text.chars().count() <= max && !text.chars().any(char::is_control)
}

/// Checks every row, in order.
///
/// The same rules, with the same messages, run in the TypeScript and Python
/// author tools (`manifest-cases.json`).
///
/// # Arguments
///
/// * `rows` - The manifest's `[[account_permissions]]`.
/// * `storefront` - Whether the plugin exports the `storefront` entrypoint.
///
/// # Errors
///
/// Returns [`Error::Message`] naming the first bad row by its index.
pub(crate) fn validate_account_permissions(
    rows: &[AccountPermissionManifest],
    storefront: bool,
) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    if !storefront {
        return Err(Error::message(
            "plugin.toml: `[[account_permissions]]` needs the `storefront` entrypoint",
        ));
    }
    if rows.len() > MAX_ACCOUNT_PERMISSIONS {
        return Err(Error::message(format!(
            "plugin.toml: at most {MAX_ACCOUNT_PERMISSIONS} [[account_permissions]] rows"
        )));
    }
    let mut keys = std::collections::BTreeSet::new();
    for (i, row) in rows.iter().enumerate() {
        let field = format!("plugin.toml: account_permissions[{i}]");
        if PermissionKey::parse(&row.key).is_none() {
            return Err(Error::message(format!(
                "{field}.key must be `[a-z][a-z0-9_]*` and at most {} chars",
                bookclerk_plugin_abi::account_permission::MAX_PERMISSION_KEY_BYTES
            )));
        }
        if !keys.insert(row.key.as_str()) {
            return Err(Error::message(format!(
                "{field}.key repeats an earlier row"
            )));
        }
        for (name, value, max) in [
            ("title", &row.title, MAX_ACCOUNT_PERMISSION_TITLE_CHARS),
            (
                "description",
                &row.description,
                MAX_ACCOUNT_PERMISSION_DESCRIPTION_CHARS,
            ),
        ] {
            if !is_one_line(value, max) {
                return Err(Error::message(format!(
                    "{field}.{name} must be one line of 1 to {max} characters"
                )));
            }
        }
    }
    Ok(())
}
