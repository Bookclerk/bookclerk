//! OAuth helpers for the guest login flow via audible-rs (LoginServer).

use audible_rs::auth::device::DeviceKind;
use audible_rs::auth::login::LoginDefaults;
use audible_rs::auth::Authenticator;

use crate::error::{AudibleError, Result};

/// Metadata returned after a successful Audible OAuth session.
#[derive(Debug, Clone)]
pub(crate) struct AuthSession {
    /// Stable Bookclerk account id for library rows and secret lookup.
    pub account_id: String,
    /// Marketplace used for the login (`us`, `uk`, …).
    pub marketplace: String,
    /// Optional operator-facing label the login started with.
    pub label: Option<String>,
}

/// LoginDefaults for the Audible LoginServer (Android + plain authfile).
///
/// Android registration is required for Widevine L3 drmlicense grants.
pub(crate) fn login_defaults(marketplace: Option<&str>) -> LoginDefaults {
    LoginDefaults {
        // No marketplace from the host: the sign-in page preselects one from
        // the browser's language and asks.
        country_code: marketplace.map(str::to_string),
        device: DeviceKind::Android,
        username: false,
        // Account identity is the Audible customer id after login — do not
        // prefill / solicit a local "account name" that could diverge from it.
        name: None,
        marketplaces: None,
        default_marketplaces: None,
        plain: true,
        embedded: true,
        preselect: Some(bookclerk_audible_catalog::marketplace_for_languages),
    }
}

/// Session metadata (account id, marketplace, label) from a completed login.
#[must_use]
pub(crate) fn session_from_authenticator(
    auth: &Authenticator,
    label: Option<String>,
) -> AuthSession {
    let marketplace = auth.locale().country_code.to_string();
    let account_id = auth
        .customer_id()
        .map(str::to_string)
        .or_else(|| label.clone())
        .unwrap_or_else(|| marketplace.clone());
    // Without a label from the person, name the account after its holder
    // rather than showing the opaque customer id.
    let label = label.or_else(|| auth.customer_name().map(str::to_string));
    AuthSession {
        account_id,
        marketplace,
        label,
    }
}

/// Export authenticator as Protection::Plain authfile bytes.
pub(crate) fn export_authfile_plain_bytes(auth: &Authenticator) -> Result<Vec<u8>> {
    let data = auth.export_value();
    let plain = audible_rs::auth::authfile::write(
        &data,
        audible_rs::auth::authfile::Protection::Plain,
        None,
    )
    .map_err(|e| AudibleError::Auth(e.to_string()))?;
    Ok(plain.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_auth() -> Authenticator {
        Authenticator::from_value(serde_json::json!({
            "country_code": "uk",
            "identity": {"customer_id": "amzn1.account.TEST"},
            "bearer": {
                "access_token": "Atna|synthetic",
                "refresh_token": "Atnr|synthetic",
                "expires": 9999999999.0
            }
        }))
        .unwrap()
    }

    #[test]
    fn login_registers_an_android_device_with_a_plain_authfile() {
        let defaults = login_defaults(Some("de"));
        assert_eq!(defaults.country_code.as_deref(), Some("de"));
        assert!(defaults.embedded, "served inside the library's own pages");
        assert!(login_defaults(None).country_code.is_none(), "the page asks");
        assert!(matches!(defaults.device, DeviceKind::Android));
        assert!(defaults.plain);
        assert!(!defaults.username);
        assert!(defaults.name.is_none());
    }

    #[test]
    fn session_is_keyed_by_customer_id() {
        let session = session_from_authenticator(&synthetic_auth(), Some("Main".into()));
        assert_eq!(session.account_id, "amzn1.account.TEST");
        assert_eq!(session.marketplace, "uk");
        assert_eq!(session.label.as_deref(), Some("Main"));
    }

    #[test]
    fn an_unlabelled_session_is_named_after_its_holder() {
        let auth = Authenticator::from_value(serde_json::json!({
            "country_code": "us",
            "identity": {"customer_id": "amzn1.account.TEST", "name": " Jane Doe "},
            "bearer": {
                "access_token": "Atna|synthetic",
                "refresh_token": "Atnr|synthetic",
                "expires": 9999999999.0
            }
        }))
        .unwrap();
        assert_eq!(
            session_from_authenticator(&auth, None).label.as_deref(),
            Some("Jane Doe")
        );
        assert_eq!(
            session_from_authenticator(&synthetic_auth(), None).label,
            None
        );
    }

    #[test]
    fn plain_authfile_round_trips() {
        let bytes = export_authfile_plain_bytes(&synthetic_auth()).unwrap();
        let back = Authenticator::load_from_bytes(&bytes, None).unwrap();
        assert_eq!(back.customer_id(), Some("amzn1.account.TEST"));
    }
}
