//! An account owner's permission for one outside service
//! (`docs/plugins/abi.md#account-permissions`).
//!
//! A storefront declares what it may ask for in `[[account_permissions]]`.
//! When a download needs a service the owner has not allowed, the guest
//! fails with [`crate::PluginError::account_permission_needed`]; the host
//! asks the owner and, once they allow it, names the pair in
//! `FetchTitleParams.accountPermissions`.
//!
//! Both halves reach people and the library's database from guests and from
//! other installs, so [`PermissionKey::parse`] and [`ServiceName::parse`]
//! are the only ways to make them.

use std::fmt;

use crate::generated::AccountPermissionGrant;

/// Longest [`PermissionKey`], in bytes.
pub const MAX_PERMISSION_KEY_BYTES: usize = 64;

/// Longest [`ServiceName`], in bytes: a DNS name and a port fit.
pub const MAX_SERVICE_NAME_BYTES: usize = 260;

/// Key of one `[[account_permissions]]` entry of a plugin's manifest: a
/// lower-case letter, then lower-case letters, digits and `_`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PermissionKey(String);

impl PermissionKey {
    /// Reads a key.
    ///
    /// # Arguments
    ///
    /// * `raw` - The key as a manifest, a guest or a caller wrote it.
    ///
    /// # Returns
    ///
    /// `None` when it is empty, longer than [`MAX_PERMISSION_KEY_BYTES`] or
    /// has another character.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        let valid = raw.len() <= MAX_PERMISSION_KEY_BYTES
            && raw.starts_with(|c: char| c.is_ascii_lowercase())
            && raw
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
        valid.then(|| Self(raw.to_owned()))
    }

    /// The key as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for PermissionKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Name of an outside service as its account's owner is shown it: a host
/// name with an optional port, or a product name.
///
/// Only ASCII letters, digits, spaces and `.-_:[]` are allowed, and it starts
/// and ends with a letter, a digit or a bracket. A URL never fits, so one
/// that holds a key is not stored or shown.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ServiceName(String);

impl ServiceName {
    /// Reads a service name.
    ///
    /// # Arguments
    ///
    /// * `raw` - The name as a guest or another install sent it.
    ///
    /// # Returns
    ///
    /// `None` when it is empty, longer than [`MAX_SERVICE_NAME_BYTES`], or
    /// not spelled as above.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        let valid = raw.len() <= MAX_SERVICE_NAME_BYTES
            && raw.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '[')
            && raw.ends_with(|c: char| c.is_ascii_alphanumeric() || c == ']')
            && raw
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b" .-_:[]".contains(&b));
        valid.then(|| Self(raw.to_owned()))
    }

    /// The name as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ServiceName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One declared permission together with the service it is about: what a
/// guest needs, what an owner is asked, and what they allow.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AccountPermission {
    /// The `[[account_permissions]]` entry.
    pub permission: PermissionKey,
    /// The outside service.
    pub service: ServiceName,
}

impl AccountPermission {
    /// Reads both halves.
    ///
    /// # Arguments
    ///
    /// * `permission` - Text for [`PermissionKey::parse`].
    /// * `service` - Text for [`ServiceName::parse`].
    ///
    /// # Returns
    ///
    /// `None` when either half is not valid.
    #[must_use]
    pub fn parse(permission: &str, service: &str) -> Option<Self> {
        Some(Self {
            permission: PermissionKey::parse(permission)?,
            service: ServiceName::parse(service)?,
        })
    }

    /// Whether `grants`, as the host sent them, hold exactly this pair.
    ///
    /// # Arguments
    ///
    /// * `grants` - `FetchTitleParams.accountPermissions`.
    #[must_use]
    pub fn is_granted(&self, grants: &[AccountPermissionGrant]) -> bool {
        grants
            .iter()
            .any(|grant| grant.permission == self.permission.0 && grant.service == self.service.0)
    }
}

impl From<AccountPermission> for AccountPermissionGrant {
    fn from(value: AccountPermission) -> Self {
        Self {
            permission: value.permission.0,
            service: value.service.0,
        }
    }
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_lower_case_words() {
        for good in ["a", "device_service", "x9_"] {
            assert_eq!(PermissionKey::parse(good).unwrap().as_str(), good);
        }
        let long = "a".repeat(MAX_PERMISSION_KEY_BYTES + 1);
        for bad in ["", "9a", "_a", "Device", "a-b", "a b", "é", long.as_str()] {
            assert_eq!(PermissionKey::parse(bad), None, "{bad:?}");
        }
        assert!(PermissionKey::parse(&long[1..]).is_some());
    }

    #[test]
    fn service_names_are_plain_and_never_urls() {
        for good in [
            "Cover Archive",
            "covers.example:8443",
            "[::1]:80",
            "My service 2",
        ] {
            assert_eq!(ServiceName::parse(good).unwrap().as_str(), good);
        }
        let long = "a".repeat(MAX_SERVICE_NAME_BYTES + 1);
        for bad in [
            "",
            " a",
            "a ",
            ".a",
            "a\nb",
            "https://covers.example/x?key=1",
            "user@covers.example",
            "a?b",
            "\u{202e}covers",
            "cdм",
            long.as_str(),
        ] {
            assert_eq!(ServiceName::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_grant_covers_its_own_pair_only() {
        let wanted = AccountPermission::parse("device_service", "covers.example").unwrap();
        assert!(!wanted.is_granted(&[]));
        assert!(wanted.is_granted(&[wanted.clone().into()]));
        for (permission, service) in [("other", "covers.example"), ("device_service", "b.example")]
        {
            let grant = AccountPermission::parse(permission, service).unwrap();
            assert!(!wanted.is_granted(&[grant.into()]));
        }
    }
}
