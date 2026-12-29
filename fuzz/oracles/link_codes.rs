//! Shared oracle for `[link_codes]`, run by the `plugin_manifest` fuzz target
//! and the `bookclerk-plugin-manifest` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The web app shows a plugin's own words beside a code, and the host sends
//! each code's hash to the queue the table names. The invariants, read off
//! the manifest as plain JSON rather than through the crate's types:
//!
//! - the queue is one the same plugin consumes, so no other plugin hears of
//!   its codes;
//! - the plugin asks to change who is linked (`patrons:write`), so an
//!   Administrator approved that;
//! - at least one kind of code is there, and no kind but `patron` and
//!   `library`;
//! - a name is 1 to 40 characters and a hint 1 to 200, not blank, and
//!   neither holds a control character such as a line break.

use bookclerk_plugin_manifest::PluginManifest;
use serde_json::Value;

/// Whether the array at `path` has an entry that `wanted` accepts.
fn any(root: &Value, path: &str, wanted: impl Fn(&Value) -> bool) -> bool {
    root.pointer(path)
        .and_then(Value::as_array)
        .is_some_and(|all| all.iter().any(wanted))
}

/// Checks the `[link_codes]` of an accepted manifest.
///
/// # Returns
///
/// How many kinds of code it takes; zero without the table.
///
/// # Panics
///
/// Panics when an accepted manifest breaks one of the invariants.
pub fn check(manifest: &PluginManifest) -> usize {
    // Every field of a manifest has a JSON form.
    #[allow(clippy::expect_used)]
    let root = serde_json::to_value(manifest).expect("a manifest is JSON");
    let Some(codes) = root.get("link_codes").and_then(Value::as_object) else {
        assert!(manifest.link_codes.is_none(), "a table was left out");
        return 0;
    };
    let queue = codes.get("queue").and_then(Value::as_str);
    assert!(
        queue.is_some()
            && any(&root, "/queues/consumers", |row| {
                row.get("queue").and_then(Value::as_str) == queue
            }),
        "link codes go to a queue the plugin does not consume"
    );
    assert!(
        any(&root, "/bindings/patrons/access", |one| one == "write"),
        "link codes without patrons:write"
    );
    let mut kinds = 0;
    for (key, row) in codes.iter().filter(|(key, _)| *key != "queue") {
        assert!(
            matches!(key.as_str(), "patron" | "library"),
            "an unknown kind of link code"
        );
        for (field, max) in [("name", 40), ("hint", 200)] {
            let text = row.get(field).and_then(Value::as_str).unwrap_or_default();
            let length = text.chars().count();
            assert!(
                (1..=max).contains(&length),
                "{key}.{field} is {length} long"
            );
            assert!(
                !text.chars().all(char::is_whitespace),
                "{key}.{field} is blank"
            );
            assert!(
                !text.chars().any(char::is_control),
                "{key}.{field} has a control"
            );
        }
        kinds += 1;
    }
    assert!(kinds > 0, "a link code table takes no code");
    kinds
}
