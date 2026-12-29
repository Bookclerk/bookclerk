//! Finds the calls to the bindings of `[bindings]`, such as `env.ACTIVITY`,
//! in a plugin's sources and compares them with the `[bindings]` rows of its manifest.
//!
//! A plugin whose manifest misses a row is refused at run time, and one that
//! asks for more than it uses makes its consent screen say so. Both are only
//! warnings: a call can sit in a part of the code that never runs, and a
//! binding can be handed around in ways no scan follows. The TypeScript and
//! Python author tools apply the same rules
//! (`crates/bookclerk-plugin-abi/fixtures/tools/binding-scan-cases.json`).

use std::collections::BTreeSet;

use bookclerk_plugin_manifest::{PluginManifest, ScopeAccess};

use crate::check::MainModuleLanguage;

/// The bindings a scan looks for. `env.PATRONS` has no parts, and
/// `env.DISCOVER.search` is a call of its own.
const BINDINGS: [&str; 4] = ["LIBRARY", "ACTIVITY", "DISCOVER", "PATRONS"];

/// What a scan found in the sources of one plugin.
#[derive(Debug, Default, PartialEq, Eq)]
struct Found {
    /// The scopes the calls need, by name.
    scopes: BTreeSet<String>,
    /// Whether a binding is used in a way the scan cannot follow.
    opaque: bool,
}

/// The scope a call needs, or `None` for a call no binding has.
///
/// # Arguments
///
/// * `binding` - The `env` name.
/// * `first` - The member after it: a part, or a method where the binding
///   has no parts.
/// * `second` - The member after that, where there is one.
fn scope_of(binding: &str, first: &str, second: Option<&str>) -> Option<String> {
    const READ: &str = "read";
    const WRITE: &str = "write";
    let access = match (binding, first, second.unwrap_or_default()) {
        ("PATRONS", "list", _) => return Some("patrons:read".to_owned()),
        (
            "PATRONS",
            "linkUrl" | "link_url" | "linked" | "unlink" | "redeemCode" | "redeem_code",
            _,
        ) => return Some("patrons:write".to_owned()),
        ("DISCOVER", "search" | "matches", _)
        | ("DISCOVER", "shelves", "list" | "get")
        | ("LIBRARY", "books", "search" | "get" | "names")
        | ("LIBRARY", "downloads" | "holdings", "list")
        | ("LIBRARY", "fingerprints", "list" | "get")
        | ("LIBRARY", "listings", "list")
        | ("ACTIVITY", "wishlist" | "follows" | "progress" | "ratings" | "reviews", "list")
        | ("ACTIVITY", "progress", "listStatuses" | "list_statuses") => READ,
        ("LIBRARY", "downloads", "request")
        | ("ACTIVITY", "wishlist" | "follows", "add" | "remove")
        | ("ACTIVITY", "ratings" | "reviews", "save" | "remove")
        | (
            "ACTIVITY",
            "progress",
            "setPosition" | "set_position" | "setFinished" | "set_finished" | "setStatus"
            | "set_status",
        ) => WRITE,
        _ => return None,
    };
    Some(format!("{}.{first}:{access}", binding.to_lowercase()))
}

/// Drops comments, so that an example in one is no call: `/* … */` and
/// whole-line `//` comments, or triple-quoted strings and whole-line `#`
/// comments in Python. A `//` after code stays, since it may be in a string.
fn without_comments(source: &str, language: MainModuleLanguage) -> String {
    let (blocks, line): (&[(&str, &str)], &str) = match language {
        MainModuleLanguage::Js => (&[("/*", "*/")], "//"),
        MainModuleLanguage::Python => (&[("\"\"\"", "\"\"\""), ("'''", "'''")], "#"),
    };
    let mut kept = String::with_capacity(source.len());
    let mut rest = source;
    while let Some((at, open, close)) = blocks
        .iter()
        .filter_map(|(open, close)| rest.find(open).map(|at| (at, *open, *close)))
        .min()
    {
        kept.push_str(&rest[..at]);
        kept.push(' ');
        let inside = &rest[at + open.len()..];
        rest = match inside.find(close) {
            Some(end) => &inside[end + close.len()..],
            None => "",
        };
    }
    kept.push_str(rest);
    kept.lines()
        .filter(|text| !text.trim_start().starts_with(line))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether `c` can be part of a name.
fn is_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '$'
}

/// Reads `.name` (or `?.name`, `!.name`) at the start of `text`.
///
/// # Returns
///
/// The name and what follows it.
fn member(text: &str) -> Option<(&str, &str)> {
    let text = text.trim_start();
    let text = text.strip_prefix(['?', '!']).unwrap_or(text);
    let text = text.strip_prefix('.')?.trim_start();
    let end = text.find(|c| !is_name(c)).unwrap_or(text.len());
    (end > 0).then(|| text.split_at(end))
}

/// Adds the calls in one source to `found`.
fn scan(source: &str, language: MainModuleLanguage, found: &mut Found) {
    let text = without_comments(source, language);
    for binding in BINDINGS {
        for (at, _) in text.match_indices(binding) {
            let rest = &text[at + binding.len()..];
            if text[..at].chars().next_back().is_some_and(is_name)
                || rest.chars().next().is_some_and(is_name)
            {
                continue;
            }
            let scope = member(rest)
                .and_then(|(first, rest)| scope_of(binding, first, member(rest).map(|m| m.0)));
            match scope {
                Some(scope) => {
                    found.scopes.insert(scope);
                }
                None => found.opaque = true,
            }
        }
    }
}

/// How a scope's row and its binding are written: `bindings.activity.ratings`
/// and `env.ACTIVITY.ratings`, with the access.
fn spelled(scope: &str) -> (String, String, &str) {
    let (area, access) = scope.split_once(':').unwrap_or((scope, "read"));
    let binding = match area.split_once('.') {
        Some((binding, part)) => format!("env.{}.{part}", binding.to_uppercase()),
        None => format!("env.{}", area.to_uppercase()),
    };
    (format!("bindings.{area}"), binding, access)
}

/// Compares the binding calls in `sources` with the manifest.
///
/// # Arguments
///
/// * `manifest` - The plugin's manifest.
/// * `sources` - Its modules, with the language of each.
///
/// # Returns
///
/// One warning for each scope a call needs and no row asks for, then one for
/// each a row asks for and no call needs.
#[must_use]
pub fn binding_warnings(
    manifest: &PluginManifest,
    sources: &[(MainModuleLanguage, String)],
) -> Vec<String> {
    let mut found = Found::default();
    for (language, source) in sources {
        scan(source, *language, &mut found);
    }
    let asked: BTreeSet<String> = manifest
        .scope_requests()
        .into_iter()
        .map(|request| request.scope.to_string())
        .collect();
    let missing = found.scopes.difference(&asked).map(|scope| {
        let (row, binding, access) = spelled(scope);
        format!(
            "warning: the plugin calls {binding}, which needs `[{row}]` with \
             `access = [\"{access}\"]` in plugin.toml; without it the call is refused."
        )
    });
    // An event row asks for the read scopes too, and needs no call.
    let rows = manifest.bindings.rows();
    let unused = rows
        .iter()
        .flat_map(|row| {
            [(ScopeAccess::Read, "read"), (ScopeAccess::Write, "write")]
                .into_iter()
                .filter(|(kind, _)| row.access.contains(kind))
                .map(|(_, name)| format!("{}:{name}", row.area.name()))
        })
        .filter(|scope| !found.opaque && !found.scopes.contains(scope))
        .map(|scope| {
            let (row, binding, access) = spelled(&scope);
            format!(
                "warning: plugin.toml asks for `{access}` in `[{row}]`, but no call to {binding} \
             needs it. Ask only for what the plugin uses."
            )
        });
    missing.chain(unused).collect()
}
