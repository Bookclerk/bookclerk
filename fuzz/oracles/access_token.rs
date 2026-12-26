//! Shared oracle for the `access_token` fuzz target and the
//! `bookclerk-player-api` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is the bearer token of `GET /oidc/userinfo`. The input is
//! read twice: as the token's text, which nobody but the key's holder can
//! make, so it is never accepted; and as a JWT header, a newline and the
//! claims, which the oracle signs itself (RSA PKCS#1 v1.5 with SHA-256) with
//! a key made when the process starts.
//!
//! The invariants: a signed token is accepted only when its header names
//! RS256, `exp` has not passed, `token_use` is `access` and `sub` is a user
//! id, and what it says is what the claims say. A plain one that meets those
//! rules is always accepted. An accepted token is refused when another key
//! signed it, when its claims or signature change, and when it is keyed with
//! the public key as a shared secret.

use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

use aws_lc_rs::hmac;
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::rsa::{KeyPair, KeySize};
use aws_lc_rs::signature::{KeyPair as _, RSA_PKCS1_SHA256};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use bookclerk_player_api::access_token::{AccessToken, AccessTokenKey};
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};

/// How close to now, in seconds, an expiry is too close to call.
const CLOCK_MARGIN: f64 = 60.0;

/// The bytes before the modulus in a 2048-bit `RSAPublicKey` (RFC 8017).
const DER_BEFORE_MODULUS: usize = 9;

/// The bytes of a 2048-bit modulus.
const MODULUS_BYTES: usize = 256;

/// The key whose tokens count, and one whose tokens never do.
static KEYS: LazyLock<(Signer, Signer)> = LazyLock::new(|| (Signer::new(), Signer::new()));

/// A key pair the oracle signs with, and the code under test's public half.
struct Signer {
    /// The private key.
    pair: KeyPair,
    /// The public key the boundary checks with.
    checks: AccessTokenKey,
}

impl Signer {
    /// Makes a random key pair.
    fn new() -> Self {
        let pair = KeyPair::generate(KeySize::Rsa2048).expect("an RSA key");
        let der = pair.public_key().as_ref();
        let modulus = &der[DER_BEFORE_MODULUS..DER_BEFORE_MODULUS + MODULUS_BYTES];
        assert_eq!(
            &der[DER_BEFORE_MODULUS + MODULUS_BYTES..],
            b"\x02\x03\x01\x00\x01"
        );
        let checks = AccessTokenKey::from_components(&URL_SAFE_NO_PAD.encode(modulus), "AQAB")
            .expect("base64url members");
        Self { pair, checks }
    }

    /// Signs `message` and returns the finished token.
    fn sign(&self, message: &str) -> String {
        let mut signature = vec![0; self.pair.public_modulus_len()];
        self.pair
            .sign(
                &RSA_PKCS1_SHA256,
                &SystemRandom::new(),
                message.as_bytes(),
                &mut signature,
            )
            .expect("a signature");
        format!("{message}.{}", URL_SAFE_NO_PAD.encode(signature))
    }
}

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - A token's text, or a header, a newline and the claims.
///
/// # Returns
///
/// Whether the signed reading was accepted.
///
/// # Panics
///
/// When the boundary disagrees with the oracle.
pub fn check(data: &[u8]) -> bool {
    let (key, other) = &*KEYS;
    assert_eq!(key.checks.verify(&String::from_utf8_lossy(data)), None);

    let newline = data.iter().position(|byte| *byte == b'\n');
    let Some((header, claims)) = newline.map(|at| (&data[..at], &data[at + 1..])) else {
        return false;
    };
    let message = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header),
        URL_SAFE_NO_PAD.encode(claims)
    );
    let header = object(header);
    let claims = object(claims);
    let token = key.sign(&message);
    let accepted = key.checks.verify(&token);
    let expected = match (&header, &claims) {
        (Some(header), Some(claims)) => expected(&header.members, &claims.members),
        _ => None,
    };
    if let Some(accepted) = &accepted {
        assert_eq!(Some(accepted), expected.as_ref(), "{message}");
    }
    if header.as_ref().is_some_and(is_plain) && claims.as_ref().is_some_and(is_clearly_current) {
        assert_eq!(accepted, expected, "{message}");
    }

    // The public key is no secret: a token keyed with it is nobody's.
    let public = hmac::Key::new(hmac::HMAC_SHA256, key.pair.public_key().as_ref());
    let tag = URL_SAFE_NO_PAD.encode(hmac::sign(&public, message.as_bytes()));
    assert_eq!(key.checks.verify(&format!("{message}.{tag}")), None);
    assert_eq!(key.checks.verify(&other.sign(&message)), None);
    assert_eq!(key.checks.verify(&format!("{message}.")), None);
    if accepted.is_some() {
        let (head, signature) = (
            message.split('.').next().unwrap_or_default(),
            token.rsplit('.').next().unwrap_or_default(),
        );
        let changed = URL_SAFE_NO_PAD
            .encode(br#"{"sub":"1","token_use":"access","scope":"openid email","exp":4102444800}"#);
        if message != format!("{head}.{changed}") {
            assert_eq!(
                key.checks.verify(&format!("{head}.{changed}.{signature}")),
                None
            );
        }
    }
    accepted.is_some()
}

/// A JSON object, read so that a repeated member shows.
struct Object {
    /// The members, the last of each name.
    members: Map<String, Value>,
    /// Whether no name comes twice. A token that repeats one may be refused.
    unique: bool,
}

impl<'de> Deserialize<'de> for Object {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(ObjectVisitor)
    }
}

/// Collects the members of an [`Object`].
struct ObjectVisitor;

impl<'de> Visitor<'de> for ObjectVisitor {
    type Value = Object;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a JSON object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Object, A::Error> {
        let mut members = Map::new();
        let mut unique = true;
        while let Some((name, value)) = map.next_entry::<String, Value>()? {
            unique &= members.insert(name, value).is_none();
        }
        Ok(Object { members, unique })
    }
}

/// The JSON object `bytes` spell, if they spell one.
fn object(bytes: &[u8]) -> Option<Object> {
    serde_json::from_slice(bytes).ok()
}

/// What a signed token must be read as, or `None` when it must be refused.
fn expected(header: &Map<String, Value>, claims: &Map<String, Value>) -> Option<AccessToken> {
    let text = |name: &str| claims.get(name).and_then(Value::as_str);
    let expires = claims.get("exp").and_then(Value::as_f64)?;
    let current = header.get("alg").and_then(Value::as_str) == Some("RS256")
        && expires > now() - CLOCK_MARGIN
        && text("token_use") == Some("access");
    if !current {
        return None;
    }
    Some(AccessToken {
        user_id: text("sub")?.parse().ok()?,
        scope: text("scope").unwrap_or("openid profile").to_owned(),
    })
}

/// Whether a header has only the members this library writes, as text.
fn is_plain(header: &Object) -> bool {
    header.unique
        && header.members.iter().all(|(name, value)| {
            ["alg", "typ", "kid"].contains(&name.as_str()) && value.is_string()
        })
}

/// Whether the claims expire, in whole seconds, well after now.
fn is_clearly_current(claims: &Object) -> bool {
    claims.unique
        && claims.members.get("exp").is_some_and(|expires| {
            expires.is_u64()
                && expires
                    .as_f64()
                    .is_some_and(|expires| expires > now() + CLOCK_MARGIN)
        })
}

/// Seconds since 1970 by this machine's clock.
fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("a clock after 1970")
        .as_secs_f64()
}
