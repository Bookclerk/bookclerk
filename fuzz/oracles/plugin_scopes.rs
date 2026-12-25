//! Shared oracle for the consent scopes a manifest asks for, run by the
//! `plugin_manifest` fuzz target and the `bookclerk-plugin-manifest` corpus
//! replay test (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The scopes are what an Administrator approves, so a manifest must never
//! ask for less than it subscribes to. The invariants, checked against an
//! independent reading of the scope's text:
//!
//! - every scope parses back from its own name, and only from that name;
//! - a consumer row asks for `:read` of its event, once per publisher it
//!   names, and a producer row for `plugins.<event>:write`;
//! - `:write` and publishers appear on `plugins.` scopes only;
//! - a row with `identity` asks for the `.identity` scope, never without the
//!   scope it extends, and a required identity makes that one required;
//! - a required scope gives a reason.

use bookclerk_plugin_manifest::{is_host_event_type, PluginManifest, Scope, ScopeRequest};

/// The request named `name`, which the manifest must have.
fn asked<'a>(requests: &'a [ScopeRequest], name: &str) -> &'a ScopeRequest {
    requests
        .iter()
        .find(|request| request.scope.to_string() == name)
        .unwrap_or_else(|| panic!("the manifest does not ask for `{name}`"))
}

/// Runs every invariant on one manifest that parsed and validated.
pub fn check(manifest: &PluginManifest) {
    let requests = manifest.scope_requests();
    for request in &requests {
        let name = request.scope.to_string();
        assert_eq!(
            name.parse::<Scope>().ok().as_ref(),
            Some(&request.scope),
            "`{name}` does not parse back to its scope"
        );
        assert!(!request.events.is_empty(), "`{name}` lets no event through");
        if name.ends_with(":write") || name.contains('@') {
            assert!(name.starts_with("plugins."), "`{name}` is not a plugin's");
        }
        if request.required {
            assert!(!request.reasons.is_empty(), "`{name}` requires no reason");
        }
        let area = name.split(['@', ':']).next().unwrap_or_default();
        if let Some(plain) = area.strip_suffix(".identity") {
            let plain = asked(&requests, &name.replacen(area, plain, 1));
            assert!(
                plain.required || !request.required,
                "`{name}` is required without the scope it extends"
            );
        }
    }

    for row in &manifest.events.consumers {
        let event = &row.event_type;
        let through: Vec<&ScopeRequest> = if is_host_event_type(event) {
            assert!(row.from.is_empty(), "`{event}` names a publisher");
            requests
                .iter()
                .filter(|request| request.events.contains(event) && !request.scope.is_identity())
                .collect()
        } else if row.from.is_empty() {
            vec![asked(&requests, &format!("plugins.{event}:read"))]
        } else {
            row.from
                .iter()
                .map(|key| asked(&requests, &format!("plugins.{event}@{key}:read")))
                .collect()
        };
        assert!(!through.is_empty(), "`{event}` needs no scope");
        for request in through {
            let name = request.scope.to_string();
            assert!(name.contains(":read"), "`{event}` asks for `{name}`");
            assert!(request.required || !row.required);
            let Some(identity) = &row.identity else {
                continue;
            };
            let end = name.find(['@', ':']).unwrap_or(name.len());
            let (area, rest) = name.split_at(end);
            let named = asked(&requests, &format!("{area}.identity{rest}"));
            assert!(named.required || !identity.required);
        }
    }
    for row in &manifest.events.producers {
        let request = asked(&requests, &format!("plugins.{}:write", row.event_type));
        assert!(request.required || !row.required);
    }
}
