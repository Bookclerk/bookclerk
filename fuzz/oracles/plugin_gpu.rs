//! Shared oracle for `[capabilities.gpu]`, run by the `plugin_manifest`
//! fuzz target and the `bookclerk-plugin-manifest` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The table asks for the node's graphics card: an opening in the jail to a
//! kernel driver, which an Administrator approves on the strength of the
//! reason shown. The invariants, restated apart from the crate's checks:
//!
//! - a manifest whose text cannot spell `gpu` asks for no card: the key is
//!   there as written, or a quoted key spells it with an escape, which
//!   takes a backslash;
//! - only a native plugin asks for one: an isolate has no way to reach a
//!   card, so a table on one is refused, never ignored;
//! - the reason shown for approval is one line of 1 to 300 characters with
//!   no control character;
//! - the canonical form keeps the table and its reason, so approval is
//!   asked for the same words whichever form of the manifest is read.

use bookclerk_plugin_manifest::{format_manifest, PluginManifest, PluginRuntimeKind};

/// Checks the invariants on one manifest that parsed from `text`.
///
/// # Returns
///
/// Whether the manifest asks for a graphics card.
///
/// # Panics
///
/// On a violation.
pub fn check(text: &str, manifest: &PluginManifest) -> bool {
    let Some(gpu) = &manifest.capabilities.gpu else {
        return false;
    };
    assert!(
        text.contains("gpu") || text.contains('\\'),
        "a card nobody asked for"
    );
    assert_eq!(
        manifest.runtime,
        PluginRuntimeKind::Native,
        "an isolate asks for a graphics card"
    );
    let reason = gpu.reason.trim();
    assert!(
        (1..=300).contains(&reason.chars().count()),
        "a reason of the wrong length"
    );
    assert!(
        !reason.chars().any(char::is_control),
        "a reason of more than one line"
    );
    if let Ok(formatted) = format_manifest(manifest) {
        assert!(
            formatted.contains("[capabilities.gpu]"),
            "the canonical form dropped the table"
        );
        let again = PluginManifest::parse(&formatted)
            .ok()
            .and_then(|manifest| manifest.capabilities.gpu);
        assert_eq!(
            again.map(|gpu| gpu.reason),
            Some(gpu.reason.clone()),
            "the canonical form changed the reason"
        );
    }
    true
}
