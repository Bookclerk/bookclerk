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
//! - a `[bindings]` row asks for one scope of its own name per access, and
//!   nothing else does without an event;
//! - publishers appear on `plugins.` scopes only, and `:write` only there and
//!   where a `[bindings]` row asks to change something;
//! - a row with `identity` asks for the `.identity` scope, never without the
//!   scope it extends, and a required identity makes that one required;
//! - a required scope gives a reason.

use std::collections::BTreeMap;

use bookclerk_plugin_manifest::{
    is_host_event_type, PluginManifest, Scope, ScopeAccess, ScopeRequest,
};

/// The scopes the `[bindings]` rows ask for, read off the rows, and whether
/// each is required.
fn binding_scopes(manifest: &PluginManifest) -> BTreeMap<String, bool> {
    let bindings = &manifest.bindings;
    let (library, activity) = (&bindings.library, &bindings.activity);
    let mut scopes = BTreeMap::new();
    let mut row = |area: &str, access: &[ScopeAccess], required: bool| {
        for access in access {
            let access = match access {
                ScopeAccess::Read => "read",
                ScopeAccess::Write => {
                    assert!(
                        area == "library.downloads"
                            || area == "patrons"
                            || area.starts_with("activity."),
                        "`{area}` can be changed"
                    );
                    "write"
                }
            };
            scopes.insert(format!("{area}:{access}"), required);
        }
    };
    for (area, binding) in [
        ("library.books", &library.books),
        ("library.downloads", &library.downloads),
        ("library.fingerprints", &library.fingerprints),
        ("library.listings", &library.listings),
        ("discover.search", &bindings.discover.search),
        ("discover.shelves", &bindings.discover.shelves),
        ("discover.matches", &bindings.discover.matches),
        ("patrons", &bindings.patrons),
    ] {
        if let Some(binding) = binding {
            row(area, &binding.access, binding.required);
        }
    }
    for (area, binding) in [
        ("library.holdings", &library.holdings),
        ("activity.wishlist", &activity.wishlist),
        ("activity.follows", &activity.follows),
        ("activity.progress", &activity.progress),
        ("activity.ratings", &activity.ratings),
        ("activity.reviews", &activity.reviews),
    ] {
        let Some(binding) = binding else { continue };
        row(area, &binding.access, binding.required);
        if let Some(identity) = &binding.identity {
            assert!(
                binding.access.contains(&ScopeAccess::Read),
                "`{area}` names someone it does not look up"
            );
            let area = format!("{area}.identity");
            row(&area, &[ScopeAccess::Read], identity.required);
        }
    }
    scopes
}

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
    let bindings = binding_scopes(manifest);
    for (name, required) in &bindings {
        assert!(asked(&requests, name).required || !required);
    }
    for request in &requests {
        let name = request.scope.to_string();
        assert_eq!(
            name.parse::<Scope>().ok().as_ref(),
            Some(&request.scope),
            "`{name}` does not parse back to its scope"
        );
        assert!(
            !request.events.is_empty() || bindings.contains_key(&name),
            "`{name}` lets nothing through"
        );
        if name.contains('@') || (name.ends_with(":write") && !bindings.contains_key(&name)) {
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
