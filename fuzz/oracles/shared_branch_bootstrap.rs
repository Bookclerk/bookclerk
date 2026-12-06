//! Shared oracle for the `shared_branch_bootstrap` fuzz target and the
//! `bookclerk-node-proto` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is the opened plaintext of a shared branch bootstrap: the
//! library's `[database]` connection (a Postgres URL, which carries its
//! credential) and its data-encryption key, which a joining shared branch
//! writes as its own bootstrap and keeps in its master key store. The
//! invariants are:
//!
//! - parsing never panics, and refuses bytes over the size limit, another
//!   version, and a bootstrap for another library or node;
//! - an accepted bootstrap's DEK is exactly 32 bytes;
//! - an accepted Postgres URL is 1 to its limit in bytes of UTF-8 with no
//!   whitespace or control character, checked here rather than through the
//!   parser's own rule;
//! - only a Postgres database is accepted, and a bootstrap with any field
//!   this version does not know (such as a separate credential) is refused;
//! - an accepted bootstrap serializes and parses back to an equal one.

use bookclerk_node_proto::{
    parse_shared_branch_bootstrap, SharedBranchDatabase, DEK_LEN, MAX_BOOTSTRAP_CREDENTIAL_BYTES,
    MAX_SHARED_BRANCH_BOOTSTRAP_BYTES, SHARED_BRANCH_BOOTSTRAP_VERSION,
};

/// The library the oracle opens bootstraps for (seeds name it).
pub const LIBRARY_ID: &str = "library-1";

/// The node the oracle opens bootstraps for (seeds name it).
pub const NODE_ID: &str = "node-1";

/// Runs every invariant on one input; panics on a violation.
pub fn check(data: &[u8]) {
    let Ok(bootstrap) = parse_shared_branch_bootstrap(data, LIBRARY_ID, NODE_ID) else {
        return;
    };
    assert!(
        data.len() <= MAX_SHARED_BRANCH_BOOTSTRAP_BYTES,
        "an oversized bootstrap parsed"
    );
    assert_eq!(
        bootstrap.v, SHARED_BRANCH_BOOTSTRAP_VERSION,
        "another bootstrap version parsed"
    );
    assert_eq!(bootstrap.library_id, LIBRARY_ID, "another library parsed");
    assert_eq!(bootstrap.node_id, NODE_ID, "another node parsed");
    assert_eq!(bootstrap.dek.len(), DEK_LEN, "a short or long DEK parsed");
    let SharedBranchDatabase::Postgres { url } = &bootstrap.database;
    check_secret(url.expose(), "Postgres URL");
    let Ok(text) = serde_json::to_vec(&bootstrap) else {
        panic!("an accepted bootstrap did not serialize");
    };
    // The library never sends a form longer than the limit.
    if text.len() > MAX_SHARED_BRANCH_BOOTSTRAP_BYTES {
        return;
    }
    // The error names only the rule; the bootstrap's secrets stay out of it.
    let back = match parse_shared_branch_bootstrap(&text, LIBRARY_ID, NODE_ID) {
        Ok(back) => back,
        Err(err) => panic!("an accepted bootstrap did not parse again: {err}"),
    };
    assert!(back == bootstrap, "a bootstrap changed across a round trip");
}

/// Panics unless `raw` is 1 to the limit in bytes of UTF-8 with no
/// whitespace or control character.
fn check_secret(raw: &[u8], what: &str) {
    assert!(
        !raw.is_empty() && raw.len() <= MAX_BOOTSTRAP_CREDENTIAL_BYTES,
        "a {what} of {} bytes parsed",
        raw.len()
    );
    let Ok(text) = std::str::from_utf8(raw) else {
        panic!("a non-UTF-8 {what} parsed");
    };
    for ch in text.chars() {
        assert!(
            !ch.is_whitespace() && !ch.is_control(),
            "a {what} with U+{:04X} parsed",
            u32::from(ch)
        );
    }
}
