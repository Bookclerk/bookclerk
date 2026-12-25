//! Shared oracle for the `local_identity` fuzz target and the
//! `bookclerk-secrets` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! Two boundaries read the same input. The daemon reads it as the challenge
//! in the body of `POST /api/local/identity`, which any direct loopback
//! caller can send. The CLI reads it as the answer, which whatever program
//! listens on the daemon's port can send.
//!
//! The invariants: a challenge is accepted exactly when it is 64 lowercase
//! hex digits. An answer is accepted exactly when it is at most 1024 bytes
//! of JSON whose `proof` is [`PROOF`], which was worked out apart from the
//! code under test, and never for another key, node, challenge or address.

use std::net::SocketAddr;

use bookclerk_secrets::local_identity::{
    is_local_identity, prove_local_identity, IdentityChallenge,
};
use bookclerk_secrets::MasterKey;
use serde_json::Value;

/// The proof for the library key `07…07`, the node `node-1`, the challenge
/// `09…09` and `127.0.0.1:8787`, from the documented HKDF-SHA256 and HMAC-SHA256 steps.
const PROOF: &str = "9dc807f1818403a8e3c1a6afccc941abe7a5f88f5414be0f0494d63c8b3099eb";

/// Which readings of an input were accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accepted {
    /// It is a challenge.
    pub challenge: bool,
    /// It is the daemon's proof.
    pub answer: bool,
}

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - A challenge's text, or an answer's body.
///
/// # Returns
///
/// Which of the two readers accepted it.
///
/// # Panics
///
/// When a reader disagrees with the oracle.
pub fn check(data: &[u8]) -> Accepted {
    let text = String::from_utf8_lossy(data);
    let is_challenge = data.len() == 64
        && data
            .iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b));
    let parsed = IdentityChallenge::parse(&text);
    assert_eq!(parsed.is_some(), is_challenge, "{text:?}");
    if let Some(challenge) = parsed {
        assert_eq!(challenge.to_hex().as_bytes(), data);
    }

    let key = MasterKey::from_test_bytes([7; 32]);
    let challenge = known_challenge("09");
    let at = address("127.0.0.1:8787");
    assert_eq!(prove_local_identity(&key, "node-1", &challenge, at), PROOF);
    let is_answer = data.len() <= 1024
        && serde_json::from_slice::<Value>(data)
            .ok()
            .as_ref()
            .and_then(Value::as_object)
            .and_then(|answer| answer.get("proof"))
            .and_then(Value::as_str)
            == Some(PROOF);
    assert_eq!(
        is_local_identity(&key, "node-1", &challenge, at, data),
        is_answer,
        "{text:?}"
    );
    if is_answer {
        // The proof stands for nothing else.
        let other_key = MasterKey::from_test_bytes([8; 32]);
        assert!(!is_local_identity(
            &other_key, "node-1", &challenge, at, data
        ));
        assert!(!is_local_identity(&key, "node-2", &challenge, at, data));
        assert!(!is_local_identity(
            &key,
            "node-1",
            &known_challenge("0a"),
            at,
            data
        ));
        for elsewhere in ["127.0.0.1:8788", "[::1]:8787"] {
            assert!(!is_local_identity(
                &key,
                "node-1",
                &challenge,
                address(elsewhere),
                data
            ));
        }
    }
    Accepted {
        challenge: is_challenge,
        answer: is_answer,
    }
}

/// The challenge whose 32 bytes are all `byte`, two hex digits.
fn known_challenge(byte: &str) -> IdentityChallenge {
    IdentityChallenge::parse(&byte.repeat(32)).expect("64 hex digits")
}

/// Parses a socket address this file spells.
fn address(text: &str) -> SocketAddr {
    text.parse().expect("a socket address")
}
