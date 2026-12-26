//! A browser's answer to a passkey challenge, read into WebAuthn's own type
//! while the request body is read ([`PasskeyAssertion`]).

use std::fmt;

use serde::de::{Deserializer, Error as _};
use serde::Deserialize;
use webauthn_rs_proto::PublicKeyCredential;

use crate::step_up::strict_object;

/// The browser's `PublicKeyCredential` from `navigator.credentials.get()`.
///
/// Reading one checks its shape: every field WebAuthn needs is there, of its
/// own type, with binary fields in base64url. It proves nothing yet; the
/// signature is checked against the challenge and the stored passkey when
/// the sign-in or step-up finishes. `Debug` prints none of it.
#[derive(Clone)]
pub struct PasskeyAssertion(Box<PublicKeyCredential>);

impl PasskeyAssertion {
    /// The credential WebAuthn verifies.
    #[must_use]
    pub fn credential(&self) -> &PublicKeyCredential {
        &self.0
    }
}

impl fmt::Debug for PasskeyAssertion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PasskeyAssertion(<redacted>)")
    }
}

impl PartialEq for PasskeyAssertion {
    /// Compares every field; `webauthn-rs-proto` gives its types no equality.
    fn eq(&self, other: &Self) -> bool {
        let (a, b) = (&*self.0, &*other.0);
        let hmac = |c: &PublicKeyCredential| {
            c.extensions
                .hmac_get_secret
                .as_ref()
                .map(|secret| (secret.output1.clone(), secret.output2.clone()))
        };
        a.id == b.id
            && a.raw_id == b.raw_id
            && a.type_ == b.type_
            && a.response.authenticator_data == b.response.authenticator_data
            && a.response.client_data_json == b.response.client_data_json
            && a.response.signature == b.response.signature
            && a.response.user_handle == b.response.user_handle
            && a.extensions.appid == b.extensions.appid
            && hmac(a) == hmac(b)
    }
}

impl Eq for PasskeyAssertion {}

impl<'de> Deserialize<'de> for PasskeyAssertion {
    /// Reads one JSON object that writes no key twice at any depth: the
    /// derived reader would also take the fields by position from an array.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        PublicKeyCredential::deserialize(strict_object(deserializer)?)
            .map(|credential| Self(Box::new(credential)))
            .map_err(D::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A well-formed assertion whose response is `response`.
    fn assertion(response: &str) -> String {
        format!(r#"{{"id":"pQEC","rawId":"pQEC","type":"public-key","response":{response}}}"#)
    }

    /// The response fields every assertion carries.
    const RESPONSE: &str = r#"{"authenticatorData":"AQ","clientDataJSON":"Ag","signature":"Aw"}"#;

    #[test]
    fn an_assertion_is_read_whole_and_never_shown() {
        let read: PasskeyAssertion = serde_json::from_str(&assertion(RESPONSE)).unwrap();
        assert_eq!(read.credential().raw_id, [0xa5, 0x01, 0x02]);
        assert_eq!(read.credential().response.signature, [3]);
        assert_eq!(format!("{read:?}"), "PasskeyAssertion(<redacted>)");
        assert_eq!(read, read.clone());
        let other = assertion(&RESPONSE.replace("Aw", "BA"));
        assert_ne!(read, serde_json::from_str(&other).unwrap());
    }

    #[test]
    fn a_credential_webauthn_cannot_read_is_refused() {
        for refused in [
            "null".to_owned(),
            "{}".to_owned(),
            r#"["pQEC","pQEC",{},{},"public-key"]"#.to_owned(),
            assertion("null"),
            assertion(RESPONSE).replace(r#""id":"pQEC""#, r#""id":"pQEC","id":"pQEC""#),
            assertion(&RESPONSE.replace(r#""AQ""#, r#""AQ","x":1,"x":2"#)),
            assertion(r#"{"authenticatorData":"AQ","clientDataJSON":"Ag"}"#),
            assertion(&RESPONSE.replace("Aw", "not base64!")),
        ] {
            assert!(
                serde_json::from_str::<PasskeyAssertion>(&refused).is_err(),
                "{refused}"
            );
        }
    }
}
