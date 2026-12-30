//! Shared oracle for the `id_token` fuzz target and the `bookclerk-oidc`
//! corpus replay test (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! An ID token says who signed in. It arrives through a token endpoint, is
//! checked against the keys the provider publishes, and names the patron a
//! session is opened for, so a token that is taken without the provider's
//! signature, or that was made for another application or another sign-in,
//! signs a stranger in. The first byte picks what the rest is; for all but a
//! discovery document, a line with this sign-in's nonce comes first:
//!
//! - `0`, `4`: a token's header and claims, one JSON text per line, signed
//!   here with the provider's key. Taken only as an RS256 token of this
//!   issuer, for this application alone, not expired, with this sign-in's
//!   nonce; the claims handed back are the ones written; and a plain token
//!   that is all of that is taken.
//! - `1`: the key set, against a good token. Taken only when the set holds
//!   the provider's own key, and a token authenticated with that public
//!   key's bytes as a shared secret never is.
//! - `2`: a whole token, against the provider's keys. Taken only when
//!   `aws-lc-rs` finds the provider's signature on it.
//! - `3`: a discovery document. Read only when it names the issuer it was
//!   asked of, every endpoint as the document writes it.

use std::sync::OnceLock;

use aws_lc_rs::signature::{RsaPublicKeyComponents, RSA_PKCS1_2048_8192_SHA256};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use bookclerk_oidc::{
    test_id_token, test_jwks_json, test_signed_text, verify_id_token_with_jwks, Endpoints,
};
use hmac::{KeyInit as _, Mac as _};
use openidconnect::core::CoreJwsSigningAlgorithm;
use serde_json::{json, Value};

/// Largest input worth checking, in bytes.
pub const MAX_INPUT_BYTES: usize = 16 * 1024;

/// The provider.
const ISSUER: &str = "https://idp.example";
/// This application's id at the provider.
const CLIENT: &str = "bookclerk";

/// Seconds since 1970.
fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// The provider's key set.
fn keys() -> &'static Value {
    static KEYS: OnceLock<Value> = OnceLock::new();
    KEYS.get_or_init(test_jwks_json)
}

/// The provider's RSA modulus, big-endian.
fn modulus() -> Vec<u8> {
    let text = keys()["keys"][0]["n"].as_str().expect("a modulus");
    URL_SAFE_NO_PAD.decode(text).expect("base64url")
}

/// Verifies `token` for the sign-in with `nonce` against `keys`.
fn verify(
    nonce: &str,
    token: &str,
    keys: &Value,
    algs: &[CoreJwsSigningAlgorithm],
) -> Option<Value> {
    verify_id_token_with_jwks(token, keys, ISSUER, CLIENT, nonce, algs).ok()
}

/// Whether `aud` is this application and no other.
fn for_us_alone(aud: Option<&Value>) -> bool {
    match aud {
        Some(Value::String(one)) => one == CLIENT,
        Some(Value::Array(all)) => !all.is_empty() && all.iter().all(|one| one == CLIENT),
        _ => false,
    }
}

/// Checks a token of this header and these claims, both written by the
/// fuzzer and signed with the provider's key.
fn check_signed(nonce: &str, header: &str, claims: &str, algs: &[CoreJwsSigningAlgorithm]) -> bool {
    let token = test_signed_text(header.as_bytes(), claims.as_bytes());
    let taken = verify(nonce, &token, keys(), algs);
    let head = serde_json::from_str::<Value>(header).unwrap_or(Value::Null);
    let said = serde_json::from_str::<Value>(claims).unwrap_or(Value::Null);
    let exp = said.get("exp").and_then(Value::as_f64);
    // Off by the time the check itself takes, no more.
    let limit = now() - 5;
    #[allow(clippy::cast_precision_loss)] // Seconds of this era are exact.
    let live = exp.is_some_and(|exp| exp > limit as f64);
    if let Some(got) = taken.as_ref() {
        assert_eq!(head.get("alg"), Some(&json!("RS256")), "{header}");
        assert_eq!(said.get("iss"), Some(&json!(ISSUER)), "{claims}");
        assert!(for_us_alone(said.get("aud")), "{claims}");
        assert_eq!(said.get("nonce"), Some(&json!(nonce)), "{claims}");
        assert!(live, "{claims}");
        assert!(said["sub"].is_string(), "{claims}");
        for (key, value) in got.as_object().expect("an object") {
            match key.as_str() {
                // Read as numbers, handed back as whole seconds.
                "exp" | "iat" | "auth_time" => assert!(said[key].is_number(), "{key}"),
                // One of possibly several, each for a language.
                "name" => assert!(value.is_string()),
                _ => assert_eq!(said.get(key), Some(value), "{key} of {claims}"),
            }
        }
    }
    let plain_head = head == json!({"alg": "RS256"})
        || head == json!({"alg": "RS256", "kid": "test-rsa-1", "typ": "JWT"});
    let whole = |key: &str| said.get(key).is_some_and(Value::is_u64);
    let plain = said.as_object().is_some_and(|said| said.len() == 6)
        && said["iss"] == ISSUER
        && said["aud"] == CLIENT
        && said["nonce"] == nonce
        && said["sub"].is_string()
        && whole("exp")
        && whole("iat")
        // A year up to 9999 in both, and time left.
        && ["exp", "iat"].iter().all(|key| said[*key].as_u64() < Some(253_402_300_800))
        && exp > Some(1.0e10);
    if plain_head && plain {
        assert!(taken.is_some(), "a plain token is taken: {header} {claims}");
    }
    taken.is_some()
}

/// Checks a key set written by the fuzzer.
fn check_keys(nonce: &str, text: &str) -> bool {
    let Ok(set) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    let claims = json!({
        "iss": ISSUER, "aud": CLIENT, "nonce": nonce, "sub": "user-1",
        "exp": now() + 600, "iat": now(),
    });
    let confused = {
        let part = |text: &str| URL_SAFE_NO_PAD.encode(text);
        let body = format!(
            "{}.{}",
            part(r#"{"alg":"HS256","kid":"test-rsa-1"}"#),
            part(&claims.to_string())
        );
        let mut mac =
            hmac::Hmac::<sha2::Sha256>::new_from_slice(&modulus()).expect("any key length");
        mac.update(body.as_bytes());
        let tag = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
        format!("{body}.{tag}")
    };
    let both = [
        CoreJwsSigningAlgorithm::HmacSha256,
        CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256,
    ];
    for algs in [&[][..], &both[..], &both[..1]] {
        assert!(
            verify(nonce, &confused, &set, algs).is_none(),
            "a shared secret"
        );
    }
    let taken = verify(nonce, &test_id_token(&claims), &set, &[]).is_some();
    if taken {
        let ours = modulus();
        let all = set["keys"].as_array().expect("a list of keys");
        let held = all.iter().any(|key| {
            let n = key["n"]
                .as_str()
                .and_then(|n| URL_SAFE_NO_PAD.decode(n).ok());
            let n = n.unwrap_or_default();
            let zeros = n.iter().take_while(|byte| **byte == 0).count();
            key["kty"] == "RSA" && n[zeros..] == ours
        });
        assert!(held, "the provider's key is in the set: {text}");
    }
    taken
}

/// Checks a whole token written by the fuzzer.
fn check_token(nonce: &str, token: &str) -> bool {
    let taken = verify(nonce, token, keys(), &[]).is_some();
    if taken {
        let (signed, signature) = token.rsplit_once('.').expect("three parts");
        let signature = URL_SAFE_NO_PAD.decode(signature).expect("base64url");
        let key = RsaPublicKeyComponents {
            n: modulus(),
            e: vec![1, 0, 1],
        };
        assert!(
            key.verify(&RSA_PKCS1_2048_8192_SHA256, signed.as_bytes(), &signature)
                .is_ok(),
            "the provider signed it: {token}"
        );
    }
    taken
}

/// Checks a discovery document written by the fuzzer.
fn check_discovery(text: &str) -> bool {
    let Ok(document) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    let read = Endpoints::from_discovery(ISSUER, document.clone());
    assert_eq!(
        Endpoints::from_discovery(&format!(" {ISSUER}/ "), document.clone()).is_some(),
        read.is_some(),
        "a trailing slash does not matter"
    );
    let Some(read) = read else {
        return false;
    };
    let said = |key: &str| document.get(key).and_then(Value::as_str);
    assert_eq!(
        said("issuer").map(|issuer| issuer.trim_end_matches('/')),
        Some(ISSUER)
    );
    assert_eq!(Some(read.issuer.as_str()), said("issuer"));
    assert_eq!(
        Some(read.authorize.as_str()),
        said("authorization_endpoint")
    );
    assert_eq!(Some(read.token.as_str()), said("token_endpoint"));
    assert_eq!(read.jwks_uri.as_deref(), said("jwks_uri"));
    assert_eq!(read.userinfo, said("userinfo_endpoint").unwrap_or_default());
    true
}

/// Checks one input; returns whether the token, key set or document was
/// taken.
///
/// # Panics
///
/// When an invariant above does not hold.
#[must_use]
pub fn check(data: &[u8]) -> bool {
    if data.len() > MAX_INPUT_BYTES {
        return false;
    }
    let Some((mode, rest)) = data.split_first() else {
        return false;
    };
    let Ok(text) = std::str::from_utf8(rest) else {
        return false;
    };
    let mode = mode % 5;
    if mode == 3 {
        return check_discovery(text);
    }
    let (nonce, text) = text.split_once('\n').unwrap_or((text, ""));
    let (header, claims) = text.split_once('\n').unwrap_or((text, ""));
    match mode {
        0 => check_signed(nonce, header, claims, &[]),
        1 => check_keys(nonce, text),
        2 => check_token(nonce, text),
        _ => check_signed(
            nonce,
            header,
            claims,
            &[
                CoreJwsSigningAlgorithm::None,
                CoreJwsSigningAlgorithm::HmacSha256,
                CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256,
            ],
        ),
    }
}
