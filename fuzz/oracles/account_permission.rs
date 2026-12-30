//! Shared oracle for the `account_permission` fuzz target and the
//! `bookclerk-plugin-abi` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is the error a jailed storefront answers `fetchTitle` with
//! when it needs an outside service its account's owner has not allowed
//! ([`PluginError::needed_account_permission`]). The host stores the named
//! permission and service and shows the service to the owner, so a guest must
//! not get a link, markup or a key onto that page. An input is the error's
//! wire code, a line break, and its `details` as JSON.
//!
//! The invariant, checked against this file's own reading of the characters:
//! a permission is read exactly when the code is `forbidden`, `reason` is
//! `account_permission_needed`, `permission` is 1 to 64 characters of
//! `a-z`, `0-9` and `_` that start with a letter, and `service` is 1 to 260
//! characters of ASCII letters, digits, spaces and `.-_:[]` that start with a
//! letter, a digit or `[` and end with a letter, a digit or `]`. What is read
//! is the text the guest sent, and as a grant it allows itself and nothing
//! that differs in either half.

use bookclerk_plugin_abi::{AccountPermission, AccountPermissionGrant, PluginError};
use serde_json::{Map, Value};

/// Largest input worth checking; a real error is under 500 bytes.
pub const MAX_INPUT_BYTES: usize = 4096;

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - The error, as the module docs lay it out.
///
/// # Returns
///
/// True when the host reads a permission from it.
///
/// # Panics
///
/// When the host disagrees with the oracle.
pub fn check(data: &[u8]) -> bool {
    if data.len() > MAX_INPUT_BYTES {
        return false;
    }
    let Ok(text) = std::str::from_utf8(data) else {
        return false;
    };
    let (code, details) = text.split_once('\n').unwrap_or((text, ""));
    let details: Option<Map<String, Value>> = serde_json::from_str(details).ok();
    let mut err = PluginError::from_wire(code, "synthetic");
    err.details.clone_from(&details);

    let got = err.needed_account_permission();
    let want = details.filter(|_| code == "forbidden").and_then(expected);
    let Some((permission, service)) = want else {
        assert!(got.is_none(), "read a permission the rules refuse");
        return false;
    };
    let Some(got) = got else {
        panic!("nothing read from {text:?}");
    };
    assert_eq!(got.permission.as_str(), permission);
    assert_eq!(got.service.as_str(), service);
    check_grant(&got);
    true
}

/// The permission and service the rules above allow in `details`.
fn expected(details: Map<String, Value>) -> Option<(String, String)> {
    let text = |name: &str| match details.get(name) {
        Some(Value::String(text)) => Some(text.clone()),
        _ => None,
    };
    if text("reason")? != "account_permission_needed" {
        return None;
    }
    let (permission, service) = (text("permission")?, text("service")?);
    let key: Vec<char> = permission.chars().collect();
    let key_ok = matches!(key.first(), Some('a'..='z'))
        && key.len() <= 64
        && key.iter().all(|c| matches!(c, 'a'..='z' | '0'..='9' | '_'));
    let name: Vec<char> = service.chars().collect();
    let plain = |c: &char| matches!(c, 'a'..='z' | 'A'..='Z' | '0'..='9');
    let name_ok = name.len() <= 260
        && name.first().is_some_and(|c| plain(c) || *c == '[')
        && name.last().is_some_and(|c| plain(c) || *c == ']')
        && name
            .iter()
            .all(|c| plain(c) || matches!(c, ' ' | '.' | '-' | '_' | ':' | '[' | ']'));
    (key_ok && name_ok).then_some((permission, service))
}

/// Checks that `needed`, once allowed, allows itself and no other pair.
fn check_grant(needed: &AccountPermission) {
    let grant = AccountPermissionGrant::from(needed.clone());
    assert!(needed.is_granted(std::slice::from_ref(&grant)));
    for other in [
        AccountPermissionGrant {
            permission: format!("{}x", grant.permission),
            ..grant.clone()
        },
        AccountPermissionGrant {
            service: format!("{}x", grant.service),
            ..grant
        },
    ] {
        assert!(!needed.is_granted(&[other]));
    }
    assert!(!needed.is_granted(&[]));
}
