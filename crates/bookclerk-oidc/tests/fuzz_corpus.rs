//! Replays the checked-in `id_token` and `sign_in_profile` fuzz corpora in PR
//! CI (no libFuzzer required), so an answer that once got past sign-in stays
//! refused (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! `UPDATE_FUZZ_SEEDS=1` rewrites the generated seeds; without it the test
//! fails when a generated seed no longer matches its file.
// Test code: a failed assertion or a missing corpus file is the test failing.
#![allow(clippy::missing_panics_doc, clippy::expect_used, clippy::unwrap_used)]

use std::path::{Path, PathBuf};

use bookclerk_oidc::{test_id_token, test_jwks_json};
use serde_json::{json, Value};

/// The `id_token` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/id_token.rs"]
mod id_token;

/// The `sign_in_profile` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/sign_in_profile.rs"]
mod sign_in_profile;

/// Every file in `fuzz/corpus/<target>/`, with its name, sorted.
fn corpus(target: &str) -> Vec<(String, Vec<u8>)> {
    let dir = corpus_dir(target);
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .expect("fuzz corpus")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| path.is_file())
        .map(|path| {
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("");
            (name.to_owned(), std::fs::read(&path).expect("read seed"))
        })
        .collect();
    files.sort();
    assert!(!files.is_empty(), "empty {target} corpus");
    files
}

/// `fuzz/corpus/<target>`.
fn corpus_dir(target: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/corpus")
        .join(target)
}

/// The `id_token` seeds made with the test key: whole tokens and key sets.
fn signed_seeds() -> Vec<(&'static str, Vec<u8>)> {
    let claims = json!({
        "iss": "https://idp.example",
        "aud": "bookclerk",
        "sub": "user-1",
        // The start of 2100.
        "exp": 4_102_444_800_u64,
        "iat": 1_700_000_000,
        "nonce": "n-0S6_WzA2Mj",
    });
    let token = test_id_token(&claims);
    let (signed, _) = token.rsplit_once('.').expect("three parts");
    let seed = |mode: u8, text: &str| {
        let nonce = claims["nonce"].as_str().expect("text");
        let mut bytes = vec![mode];
        bytes.extend_from_slice(format!("{nonce}\n{text}").as_bytes());
        bytes
    };
    let keys = test_jwks_json();
    let with = |change: &dyn Fn(&mut Value)| {
        let mut keys = keys.clone();
        change(&mut keys["keys"][0]);
        seed(1, &keys.to_string())
    };
    vec![
        ("accepted-token", seed(2, &token)),
        ("token-unsigned", seed(2, &format!("{signed}."))),
        ("token-two-parts", seed(2, signed)),
        ("accepted-keys", seed(1, &keys.to_string())),
        (
            "keys-other-modulus",
            with(&|key| key["n"] = json!(key["n"].as_str().expect("text").replace("qyf", "qyg"))),
        ),
        (
            "keys-for-encryption",
            with(&|key| key["use"] = json!("enc")),
        ),
        ("keys-other-id", with(&|key| key["kid"] = json!("other"))),
        (
            "keys-as-secret",
            with(&|key| *key = json!({"kty": "oct", "kid": "test-rsa-1", "k": key["n"]})),
        ),
        ("keys-none", seed(1, r#"{"keys":[]}"#)),
    ]
}

#[test]
fn generated_seeds_are_current() {
    for (name, bytes) in signed_seeds() {
        let path = corpus_dir("id_token").join(name);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            std::fs::write(&path, &bytes).expect("write seed");
        }
        assert!(
            std::fs::read(&path).expect("read seed") == bytes,
            "{name} is stale; rerun with UPDATE_FUZZ_SEEDS=1"
        );
    }
}

/// Runs `check` on every seed of `target`; seeds it takes say so in their
/// name.
fn replay(target: &str, check: impl Fn(&[u8]) -> bool) {
    let mut taken = 0;
    for (name, bytes) in corpus(target) {
        let ok = check(&bytes);
        assert_eq!(ok, name.starts_with("accepted"), "{target} seed {name}");
        taken += usize::from(ok);
    }
    assert!(taken > 0, "no {target} seed was taken");
}

#[test]
fn fuzz_corpus_id_token_holds_invariants() {
    replay("id_token", id_token::check);
}

#[test]
fn fuzz_corpus_sign_in_profile_holds_invariants() {
    replay("sign_in_profile", sign_in_profile::check);
}
