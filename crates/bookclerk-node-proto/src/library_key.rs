//! The library's own identity key, and what it signs.
//!
//! A library's TLS often ends at a proxy or a tunnel's edge, which can read
//! and rewrite what a branch and the library say to each other. The library
//! therefore has a long-lived Ed25519 key. A branch pins its public half
//! ([`LibraryKey`]) when it joins, from the invite or, for a sign-in, from
//! the library's `info`, and accepts only answers that key signed:
//!
//! - the enroll answer ([`EnrollAnswerContext`]), which names the public
//!   keys the library recorded, so a swapped one is noticed;
//! - the socket's `welcome` ([`WelcomeContext`]), which carries the box key
//!   the branch seals store sign-ins to.
//!
//! An invite's secret never travels: it derives an Ed25519 key
//! ([`invite_public_key`]), the library keeps the public half, and the
//! joining branch signs its own keys with it ([`InviteContext`]).

use std::fmt;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use ed25519_dalek::{Signature, Signer as _, SigningKey};
use serde::{Deserialize, Serialize};
use sha2::Digest as _;
use zeroize::Zeroizing;

use crate::keys::validate_sign_public_key;
use crate::shared_branch::ConnectionType;
use crate::signature::{AuthError, NONCE_LEN};

/// Domain tag of a signed `welcome`.
const WELCOME_DOMAIN: &[u8] = b"bookclerk-library-welcome-v1";

/// Domain tag of a signed enroll answer.
const ENROLL_ANSWER_DOMAIN: &[u8] = b"bookclerk-library-enroll-v1";

/// Domain tag of a redeemed invite.
const INVITE_DOMAIN: &[u8] = b"bookclerk-invite-redeem-v1";

/// Tag the key of an invite is derived under.
const INVITE_KEY_DOMAIN: &[u8] = b"bookclerk-invite-key-v1\0";

/// A library's Ed25519 public identity key: a canonical prime-order point.
/// Its text form is base64url without padding, 43 characters, which people
/// also compare as the library's fingerprint.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct LibraryKey([u8; 32]);

impl LibraryKey {
    /// The key of `seed`'s public half.
    #[must_use]
    pub fn of_seed(seed: &[u8; 32]) -> Self {
        Self(crate::keys::sign_public_key(seed))
    }

    /// Parses the text form.
    ///
    /// # Errors
    ///
    /// Returns [`AuthError::Key`] for anything but the canonical base64url
    /// text of a valid key.
    pub fn parse(raw: &str) -> Result<Self, AuthError> {
        let bytes: [u8; 32] = URL_SAFE_NO_PAD
            .decode(raw)
            .ok()
            .and_then(|raw| raw.try_into().ok())
            .ok_or(AuthError::Key)?;
        validate_sign_public_key(&bytes).map_err(|_| AuthError::Key)?;
        Ok(Self(bytes))
    }

    /// The raw public key.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Checks that this library signed a `welcome` for `ctx`.
    ///
    /// # Errors
    ///
    /// Returns [`AuthError`] when the signature is malformed or does not
    /// verify.
    pub fn verify_welcome(&self, ctx: &WelcomeContext<'_>, sig: &str) -> Result<(), AuthError> {
        verify(&self.0, &ctx.transcript(), sig)
    }

    /// Checks that this library signed an enroll answer for `ctx`.
    ///
    /// # Errors
    ///
    /// Returns [`AuthError`] when the signature is malformed or does not
    /// verify.
    pub fn verify_enroll_answer(
        &self,
        ctx: &EnrollAnswerContext<'_>,
        sig: &str,
    ) -> Result<(), AuthError> {
        verify(&self.0, &ctx.transcript(), sig)
    }
}

impl fmt::Display for LibraryKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&URL_SAFE_NO_PAD.encode(self.0))
    }
}

impl fmt::Debug for LibraryKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LibraryKey({self})")
    }
}

impl Serialize for LibraryKey {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for LibraryKey {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(serde::de::Error::custom)
    }
}

/// What the library signs in a `welcome`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WelcomeContext<'a> {
    /// The library id.
    pub library_id: &'a str,
    /// The welcomed node.
    pub node_id: &'a str,
    /// The node's incarnation from its hello.
    pub incarnation: &'a str,
    /// The nonce the node sent in its hello, so an old welcome can't be
    /// played back.
    pub node_nonce: &'a [u8; NONCE_LEN],
    /// The nonce of the library's challenge.
    pub library_nonce: &'a [u8; NONCE_LEN],
    /// The library's origin as [`crate::canonical_origin`] spells it.
    pub owner_origin: &'a str,
    /// The library's box key for this connection.
    pub box_key: &'a [u8; 32],
}

impl WelcomeContext<'_> {
    /// The signed bytes.
    fn transcript(&self) -> Vec<u8> {
        transcript(
            WELCOME_DOMAIN,
            &[
                self.library_id.as_bytes(),
                self.node_id.as_bytes(),
                self.incarnation.as_bytes(),
                self.node_nonce,
                self.library_nonce,
                self.owner_origin.as_bytes(),
                self.box_key,
            ],
        )
    }
}

/// What the library signs in an enroll answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnrollAnswerContext<'a> {
    /// The library id.
    pub library_id: &'a str,
    /// The node id recorded for the joining install.
    pub node_id: &'a str,
    /// The Ed25519 key the library recorded for the node.
    pub sign_public_key: &'a [u8],
    /// The X25519 key the library recorded for the node.
    pub box_public_key: &'a [u8],
    /// The connection type recorded.
    pub connection: ConnectionType,
    /// The sealed shared branch bootstrap, as sent.
    pub bootstrap: Option<&'a str>,
    /// The sealed store accounts, as sent.
    pub accounts: Option<&'a str>,
}

impl EnrollAnswerContext<'_> {
    /// The signed bytes. A sealed part that is absent and an empty one read
    /// the same: neither opens.
    fn transcript(&self) -> Vec<u8> {
        transcript(
            ENROLL_ANSWER_DOMAIN,
            &[
                self.library_id.as_bytes(),
                self.node_id.as_bytes(),
                self.sign_public_key,
                self.box_public_key,
                self.connection.as_str().as_bytes(),
                self.bootstrap.unwrap_or_default().as_bytes(),
                self.accounts.unwrap_or_default().as_bytes(),
            ],
        )
    }
}

/// What a joining branch signs with an invite's key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InviteContext<'a> {
    /// The library the invite is for.
    pub library_key: &'a LibraryKey,
    /// The invite's link id.
    pub link_id: &'a str,
    /// The branch's Ed25519 public key.
    pub sign_public_key: &'a [u8],
    /// The branch's X25519 public key.
    pub box_public_key: &'a [u8],
    /// The Bookclerk version the branch reports.
    pub software_version: &'a str,
}

impl InviteContext<'_> {
    /// The signed bytes.
    fn transcript(&self) -> Vec<u8> {
        transcript(
            INVITE_DOMAIN,
            &[
                self.library_key.as_bytes(),
                self.link_id.as_bytes(),
                self.sign_public_key,
                self.box_public_key,
                self.software_version.as_bytes(),
            ],
        )
    }
}

/// Signs a `welcome` with the library key of `seed`; base64url without
/// padding.
#[must_use]
pub fn sign_welcome(seed: &[u8; 32], ctx: &WelcomeContext<'_>) -> String {
    sign(seed, &ctx.transcript())
}

/// Signs an enroll answer with the library key of `seed`; base64url without
/// padding.
#[must_use]
pub fn sign_enroll_answer(seed: &[u8; 32], ctx: &EnrollAnswerContext<'_>) -> String {
    sign(seed, &ctx.transcript())
}

/// Signs the redeem of the invite with `secret`; base64url without padding.
#[must_use]
pub fn sign_invite(secret: &str, ctx: &InviteContext<'_>) -> String {
    sign(&invite_seed(secret), &ctx.transcript())
}

/// Checks a redeem against the invite's public key
/// ([`invite_public_key`]).
///
/// # Errors
///
/// Returns [`AuthError`] when the key is invalid, or the signature is
/// malformed or does not verify.
pub fn verify_invite(
    public_key: &[u8; 32],
    ctx: &InviteContext<'_>,
    sig: &str,
) -> Result<(), AuthError> {
    verify(public_key, &ctx.transcript(), sig)
}

/// The public half of the key an invite's `secret` derives. The secret
/// holds 256 random bits, so the key does not give it away.
#[must_use]
pub fn invite_public_key(secret: &str) -> [u8; 32] {
    crate::keys::sign_public_key(&invite_seed(secret))
}

/// The Ed25519 seed of an invite's `secret`.
fn invite_seed(secret: &str) -> Zeroizing<[u8; 32]> {
    let mut hasher = sha2::Sha256::new();
    hasher.update(INVITE_KEY_DOMAIN);
    hasher.update(secret.as_bytes());
    Zeroizing::new(hasher.finalize().into())
}

/// The domain tag, then each field as a 4-byte big-endian length and its
/// bytes.
fn transcript(domain: &[u8], fields: &[&[u8]]) -> Vec<u8> {
    let mut out = domain.to_vec();
    for field in fields {
        // Request and answer bodies are bounded far below 4 GiB.
        let len = u32::try_from(field.len()).unwrap_or(u32::MAX);
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(field);
    }
    out
}

/// Signs `message` with the key of `seed`.
fn sign(seed: &[u8; 32], message: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(SigningKey::from_bytes(seed).sign(message).to_bytes())
}

/// Strictly verifies `sig` (no malleable or small-order signatures).
fn verify(public_key: &[u8; 32], message: &[u8], sig: &str) -> Result<(), AuthError> {
    let key = validate_sign_public_key(public_key).map_err(|_| AuthError::Key)?;
    let bytes: [u8; 64] = URL_SAFE_NO_PAD
        .decode(sig)
        .ok()
        .and_then(|raw| raw.try_into().ok())
        .ok_or(AuthError::Malformed)?;
    key.verify_strict(message, &Signature::from_bytes(&bytes))
        .map_err(|_| AuthError::Mismatch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_library_key_reads_only_its_own_text() {
        let key = LibraryKey::of_seed(&[7; 32]);
        let text = key.to_string();
        assert_eq!(text.len(), 43);
        assert_eq!(LibraryKey::parse(&text), Ok(key));
        let json = serde_json::to_string(&key).unwrap();
        assert_eq!(serde_json::from_str::<LibraryKey>(&json).unwrap(), key);
        let identity = URL_SAFE_NO_PAD.encode([0u8; 32]);
        for bad in [
            "",
            "abc",
            &format!("{text}="),
            &format!(" {text}"),
            &identity,
        ] {
            assert_eq!(LibraryKey::parse(bad), Err(AuthError::Key), "{bad}");
        }
    }

    #[test]
    fn a_welcome_binds_every_field() {
        let seed = [7; 32];
        let key = LibraryKey::of_seed(&seed);
        let ctx = WelcomeContext {
            library_id: "library",
            node_id: "node",
            incarnation: "inc",
            node_nonce: &[1; NONCE_LEN],
            library_nonce: &[2; NONCE_LEN],
            owner_origin: "https://owner.example",
            box_key: &[3; 32],
        };
        let sig = sign_welcome(&seed, &ctx);
        assert_eq!(key.verify_welcome(&ctx, &sig), Ok(()));
        for other in [
            WelcomeContext {
                library_id: "l",
                ..ctx
            },
            WelcomeContext {
                node_id: "n",
                ..ctx
            },
            WelcomeContext {
                incarnation: "i",
                ..ctx
            },
            WelcomeContext {
                node_nonce: &[9; NONCE_LEN],
                ..ctx
            },
            WelcomeContext {
                library_nonce: &[9; NONCE_LEN],
                ..ctx
            },
            WelcomeContext {
                owner_origin: "https://evil.example",
                ..ctx
            },
            WelcomeContext {
                box_key: &[9; 32],
                ..ctx
            },
        ] {
            assert_eq!(
                key.verify_welcome(&other, &sig),
                Err(AuthError::Mismatch),
                "{other:?}"
            );
        }
        let stranger = LibraryKey::of_seed(&[8; 32]);
        assert_eq!(
            stranger.verify_welcome(&ctx, &sig),
            Err(AuthError::Mismatch)
        );
        assert_eq!(key.verify_welcome(&ctx, ""), Err(AuthError::Malformed));
    }

    #[test]
    fn an_enroll_answer_binds_the_recorded_keys_and_what_it_carries() {
        let seed = [7; 32];
        let key = LibraryKey::of_seed(&seed);
        let ctx = EnrollAnswerContext {
            library_id: "library",
            node_id: "node",
            sign_public_key: &[1; 32],
            box_public_key: &[2; 32],
            connection: ConnectionType::Branch,
            bootstrap: None,
            accounts: Some("sealed"),
        };
        let sig = sign_enroll_answer(&seed, &ctx);
        assert_eq!(key.verify_enroll_answer(&ctx, &sig), Ok(()));
        for other in [
            EnrollAnswerContext {
                library_id: "l",
                ..ctx
            },
            EnrollAnswerContext {
                node_id: "n",
                ..ctx
            },
            EnrollAnswerContext {
                sign_public_key: &[9; 32],
                ..ctx
            },
            EnrollAnswerContext {
                box_public_key: &[9; 32],
                ..ctx
            },
            EnrollAnswerContext {
                connection: ConnectionType::SharedBranch,
                ..ctx
            },
            EnrollAnswerContext {
                bootstrap: Some("sealed"),
                accounts: None,
                ..ctx
            },
            EnrollAnswerContext {
                accounts: None,
                ..ctx
            },
        ] {
            assert_eq!(
                key.verify_enroll_answer(&other, &sig),
                Err(AuthError::Mismatch),
                "{other:?}"
            );
        }
    }

    #[test]
    fn an_invite_signs_the_keys_of_the_branch_that_holds_it() {
        let library_key = LibraryKey::of_seed(&[7; 32]);
        let public = invite_public_key("the-secret");
        let ctx = InviteContext {
            library_key: &library_key,
            link_id: "link",
            sign_public_key: &[1; 32],
            box_public_key: &[2; 32],
            software_version: "0.4.0",
        };
        let sig = sign_invite("the-secret", &ctx);
        assert_eq!(verify_invite(&public, &ctx, &sig), Ok(()));
        assert_eq!(
            verify_invite(&public, &ctx, &sign_invite("another", &ctx)),
            Err(AuthError::Mismatch)
        );
        let stranger = LibraryKey::of_seed(&[8; 32]);
        for other in [
            InviteContext {
                library_key: &stranger,
                ..ctx
            },
            InviteContext {
                link_id: "l",
                ..ctx
            },
            InviteContext {
                sign_public_key: &[9; 32],
                ..ctx
            },
            InviteContext {
                box_public_key: &[9; 32],
                ..ctx
            },
            InviteContext {
                software_version: "9",
                ..ctx
            },
        ] {
            assert_eq!(
                verify_invite(&public, &other, &sig),
                Err(AuthError::Mismatch),
                "{other:?}"
            );
        }
    }
}
