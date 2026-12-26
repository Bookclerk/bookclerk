//! How a local program knows it is talking to this library's daemon.
//!
//! The daemon listens on a loopback port, and any program on the computer
//! can listen there instead while the daemon is stopped or bound elsewhere.
//! So before the CLI sends the operator token to a loopback address, it
//! sends a fresh random [`IdentityChallenge`], and only a daemon that holds
//! the same library key can answer it: the proof is an HMAC-SHA256, under
//! the key for [`KeyPurpose::LocalIdentity`], of the challenge, of the
//! address the daemon was reached at and of the node it runs as.
//!
//! The address is what stops a program in the middle. One that listens on
//! `[::1]:8787` and passes the challenge on to the real daemon at
//! `127.0.0.1:8787` gets a proof for `127.0.0.1:8787`, which is not where
//! the CLI connected. The node stops one that passes it on to another
//! computer, where a node of the same library has the same key and the same
//! address.
//!
//! Both sides are free of I/O here: the daemon parses a challenge and
//! proves, the CLI checks the answer's bytes. The `local_identity` fuzz
//! target drives both.

use std::net::{IpAddr, SocketAddr};

use hmac::{Hmac, KeyInit, Mac};
use rand::Rng;
use sha2::Sha256;

use crate::key_purpose::KeyPurpose;
use crate::master_key::MasterKey;

/// Longest answer the CLI reads from whatever listens on the port, in bytes.
pub const MAX_IDENTITY_ANSWER_BYTES: usize = 1024;

/// What the proof's HMAC input starts with.
const PROOF_LABEL: &[u8] = b"bookclerk local identity proof\0";

/// Random bytes a caller asks the daemon to prove itself with, used once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentityChallenge([u8; 32]);

impl IdentityChallenge {
    /// A new challenge from the operating system's random source.
    #[must_use]
    pub fn random() -> Self {
        let mut bytes = [0u8; 32];
        rand::rand_core::UnwrapErr(rand::rngs::SysRng).fill_bytes(&mut bytes);
        Self(bytes)
    }

    /// Reads a challenge as the daemon receives it.
    ///
    /// # Arguments
    ///
    /// * `text` - The caller's text.
    ///
    /// # Returns
    ///
    /// The challenge, or `None` unless the text is exactly 64 lowercase hex
    /// digits.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        parse_hex(text).map(Self)
    }

    /// The challenge as the 64 lowercase hex digits a request carries.
    #[must_use]
    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }
}

/// 32 bytes from exactly 64 lowercase hex digits.
fn parse_hex(text: &str) -> Option<[u8; 32]> {
    let lowercase = text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if text.len() != 64 || !lowercase {
        return None;
    }
    hex::decode(text).ok()?.try_into().ok()
}

/// The HMAC both sides compute, ready to finish or to verify.
fn proof_mac(
    key: &MasterKey,
    node_id: &str,
    challenge: &IdentityChallenge,
    at: SocketAddr,
) -> Hmac<Sha256> {
    // HMAC takes a key of any length, so this never fails.
    #[allow(clippy::expect_used)]
    let mut mac = Hmac::<Sha256>::new_from_slice(key.subkey(KeyPurpose::LocalIdentity).as_slice())
        .expect("HMAC key");
    mac.update(PROOF_LABEL);
    mac.update(&challenge.0);
    // A dual-stack socket reports an IPv4 peer's address as mapped IPv6.
    match at.ip().to_canonical() {
        IpAddr::V4(ip) => {
            mac.update(&[4]);
            mac.update(&ip.octets());
        }
        IpAddr::V6(ip) => {
            mac.update(&[6]);
            mac.update(&ip.octets());
        }
    }
    mac.update(&at.port().to_be_bytes());
    // Last, since it is the one part without a fixed length.
    mac.update(node_id.as_bytes());
    mac
}

/// The daemon's answer to a challenge.
///
/// # Arguments
///
/// * `key` - The library key.
/// * `node_id` - The node the daemon runs as (`node-identity.json`).
/// * `challenge` - What the caller sent.
/// * `local` - The daemon's own end of the connection the challenge came in
///   on (the accepted socket's address, never the listener's).
///
/// # Returns
///
/// The proof as 64 lowercase hex digits.
#[must_use]
pub fn prove_local_identity(
    key: &MasterKey,
    node_id: &str,
    challenge: &IdentityChallenge,
    local: SocketAddr,
) -> String {
    hex::encode(
        proof_mac(key, node_id, challenge, local)
            .finalize()
            .into_bytes(),
    )
}

/// Whether an answer proves that this library's daemon sent it.
///
/// # Arguments
///
/// * `key` - The library key.
/// * `node_id` - This computer's node (`node-identity.json`).
/// * `challenge` - The challenge that was sent, never used before.
/// * `dialled` - The address the caller connected to.
/// * `answer` - The response body, from whatever listens there: JSON with
///   the proof as `proof`.
///
/// # Returns
///
/// `true` only for a body of at most [`MAX_IDENTITY_ANSWER_BYTES`] that
/// holds the proof for this key, node, challenge and address. The comparison
/// takes the same time wherever the proof differs.
#[must_use]
pub fn is_local_identity(
    key: &MasterKey,
    node_id: &str,
    challenge: &IdentityChallenge,
    dialled: SocketAddr,
    answer: &[u8],
) -> bool {
    if answer.len() > MAX_IDENTITY_ANSWER_BYTES {
        return false;
    }
    let Ok(answer) = serde_json::from_slice::<serde_json::Value>(answer) else {
        return false;
    };
    answer
        .get("proof")
        .and_then(serde_json::Value::as_str)
        .and_then(parse_hex)
        .is_some_and(|proof| {
            proof_mac(key, node_id, challenge, dialled)
                .verify_slice(&proof)
                .is_ok()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A library key made of `byte`.
    fn key(byte: u8) -> MasterKey {
        MasterKey::from_test_bytes([byte; 32])
    }

    /// The daemon's answer body for `proof`.
    fn body(proof: &str) -> Vec<u8> {
        serde_json::json!({ "proof": proof })
            .to_string()
            .into_bytes()
    }

    #[test]
    fn only_the_same_key_challenge_and_address_prove_the_daemon() {
        let at: SocketAddr = "127.0.0.1:8787".parse().unwrap();
        let challenge = IdentityChallenge::random();
        let answer = body(&prove_local_identity(&key(1), "node", &challenge, at));
        assert!(is_local_identity(&key(1), "node", &challenge, at, &answer));

        assert!(!is_local_identity(&key(2), "node", &challenge, at, &answer));
        let other = IdentityChallenge::random();
        assert!(!is_local_identity(&key(1), "node", &other, at, &answer));
        // Another node of the library, reached at the same address.
        assert!(!is_local_identity(
            &key(1),
            "other",
            &challenge,
            at,
            &answer
        ));
        // A program on another address or port that passed the challenge on.
        for elsewhere in ["[::1]:8787", "127.0.0.1:8788"] {
            let elsewhere = elsewhere.parse().unwrap();
            assert!(!is_local_identity(
                &key(1),
                "node",
                &challenge,
                elsewhere,
                &answer
            ));
        }
    }

    #[test]
    fn a_dual_stack_socket_proves_its_ipv4_address() {
        let challenge = IdentityChallenge::random();
        let seen: SocketAddr = "[::ffff:127.0.0.1]:8787".parse().unwrap();
        let answer = body(&prove_local_identity(&key(1), "node", &challenge, seen));
        let dialled = "127.0.0.1:8787".parse().unwrap();
        assert!(is_local_identity(
            &key(1),
            "node",
            &challenge,
            dialled,
            &answer
        ));
    }

    #[test]
    fn answers_that_are_no_proof_are_refused() {
        let at: SocketAddr = "127.0.0.1:8787".parse().unwrap();
        let challenge = IdentityChallenge::random();
        let proof = prove_local_identity(&key(1), "node", &challenge, at);
        let mut long = body(&proof);
        long.resize(MAX_IDENTITY_ANSWER_BYTES + 1, b' ');
        for answer in [
            b"".to_vec(),
            b"{}".to_vec(),
            b"[]".to_vec(),
            proof.clone().into_bytes(),
            body(""),
            body(&proof[..62]),
            body(&proof.to_uppercase()),
            body(&challenge.to_hex()),
            long,
        ] {
            assert!(!is_local_identity(&key(1), "node", &challenge, at, &answer));
        }
    }

    #[test]
    fn a_challenge_is_64_lowercase_hex_digits() {
        let challenge = IdentityChallenge::random();
        assert_eq!(
            IdentityChallenge::parse(&challenge.to_hex()),
            Some(challenge)
        );
        for bad in ["", "ab", &"A".repeat(64), &"g".repeat(64), &"a".repeat(65)] {
            assert_eq!(IdentityChallenge::parse(bad), None, "{bad}");
        }
    }
}
