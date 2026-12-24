//! Finds the `env.ACTIVITY` and `env.PATRONS` calls in a plugin's sources
//! and compares them with the `[bindings]` rows of its manifest.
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

/// The parts of `env.ACTIVITY`.
const ACTIVITY_PARTS: [&str; 5] = ["wishlist", "follows", "progress", "ratings", "reviews"];

/// What a scan found in the sources of one plugin.
#[derive(Debug, Default, PartialEq, Eq)]
struct Found {
    /// The scopes the calls need, by name.
    scopes: BTreeSet<String>,
    /// Whether a binding is used in a way the scan cannot follow.
    opaque: bool,
}

/// The access a method needs, or `None` for one no binding has.
fn access_of(binding: &str, part: &str, method: &str) -> Option<ScopeAccess> {
    match (binding, part, method) {
        ("PATRONS", _, "list")
        | ("ACTIVITY", _, "list")
        | ("ACTIVITY", "progress", "listStatuses" | "list_statuses") => Some(ScopeAccess::Read),
        ("PATRONS", _, "linkUrl" | "link_url" | "linked" | "unlink")
        | ("ACTIVITY", "wishlist" | "follows", "add" | "remove")
        | ("ACTIVITY", "ratings" | "reviews", "save" | "remove")
        | (
            "ACTIVITY",
            "progress",
            "setPosition" | "set_position" | "setFinished" | "set_finished" | "setStatus"
            | "set_status",
        ) => Some(ScopeAccess::Write),
        _ => None,
    }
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
    for binding in ["ACTIVITY", "PATRONS"] {
        for (at, _) in text.match_indices(binding) {
            let rest = &text[at + binding.len()..];
            if text[..at].chars().next_back().is_some_and(is_name)
                || rest.chars().next().is_some_and(is_name)
            {
                continue;
            }
            let call = if binding == "ACTIVITY" {
                member(rest)
                    .filter(|(part, _)| ACTIVITY_PARTS.contains(part))
                    .and_then(|(part, rest)| {
                        let access = access_of(binding, part, member(rest)?.0)?;
                        Some((format!("activity.{part}"), access))
                    })
            } else {
                member(rest)
                    .and_then(|(method, _)| access_of(binding, "", method))
                    .map(|access| ("patrons".to_owned(), access))
            };
            match call {
                Some((area, ScopeAccess::Read)) => {
                    found.scopes.insert(format!("{area}:read"));
                }
                Some((area, ScopeAccess::Write)) => {
                    found.scopes.insert(format!("{area}:write"));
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
        Some((_, part)) => format!("env.ACTIVITY.{part}"),
        None => "env.PATRONS".to_owned(),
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
    let rows = &manifest.bindings;
    let activity = &rows.activity;
    let unused = [
        ("activity.wishlist", activity.wishlist.as_ref()),
        ("activity.follows", activity.follows.as_ref()),
        ("activity.progress", activity.progress.as_ref()),
        ("activity.ratings", activity.ratings.as_ref()),
        ("activity.reviews", activity.reviews.as_ref()),
    ]
    .into_iter()
    .filter_map(|(area, row)| Some((area, &row?.access)))
    .chain(rows.patrons.as_ref().map(|row| ("patrons", &row.access)))
    .flat_map(|(area, access)| {
        [(ScopeAccess::Read, "read"), (ScopeAccess::Write, "write")]
            .into_iter()
            .filter(|(kind, _)| access.contains(kind))
            .map(move |(_, name)| format!("{area}:{name}"))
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
