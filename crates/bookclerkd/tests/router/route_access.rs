//! The access every documented route is served with, against a snapshot.
//!
//! Each feature crate registers its own routes (`routes::route_groups`), and
//! the daemon wraps each group in the auth layer its `Access` names
//! (`api::guarded`). This test lists every documented route with that
//! access and compares the list with `route_access.txt`, so a change that
//! moves a route to a looser group, or drops one, shows up as a diff a
//! reviewer has to accept. Run it with `UPDATE_ROUTE_ACCESS=1` to rewrite
//! the snapshot.

use std::collections::BTreeMap;

use bookclerkd::api::documented_groups;
use bookclerkd_core::openapi::Access;
use utoipa::openapi::path::{Operation, PathItem};

/// The snapshot, next to this file.
const SNAPSHOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/router/route_access.txt");

/// The operations of a path item with their HTTP methods, in a fixed order.
///
/// # Arguments
///
/// * `item` - One path of the document.
///
/// # Returns
///
/// `(method, operation)` for every method the path serves.
fn operations(item: &PathItem) -> Vec<(&'static str, &Operation)> {
    [
        ("GET", &item.get),
        ("PUT", &item.put),
        ("POST", &item.post),
        ("DELETE", &item.delete),
        ("OPTIONS", &item.options),
        ("HEAD", &item.head),
        ("PATCH", &item.patch),
        ("TRACE", &item.trace),
    ]
    .into_iter()
    .filter_map(|(method, op)| op.as_ref().map(|op| (method, op)))
    .collect()
}

/// The auth layers `api::guarded` puts on a group, outermost first.
///
/// # Arguments
///
/// * `access` - The group's access.
///
/// # Returns
///
/// The middleware names, or `-` for none.
fn layers(access: Access) -> &'static str {
    match access {
        Access::Public => "-",
        Access::Operator => "require_operator_auth",
        Access::OperatorOrAdministrator => "require_operator_or_administrator_auth",
        Access::OperatorOrOwner => "require_operator_or_owner_auth",
        Access::OperatorOrNodeOwner => "require_operator_or_node_owner_auth",
        Access::OperatorOrUser => "require_operator_or_user_auth",
        Access::OperatorOrPortal => "admit_clerk_token > require_operator_or_portal_auth",
        Access::Player => "admit_player_card",
    }
}

/// Every documented route, sorted by path and method, with its access.
///
/// # Returns
///
/// One line per route: method, path, access and auth layers.
///
/// # Panics
///
/// When two groups document the same method on one path: the router would
/// serve only one of them (or refuse to start), and the document would
/// silently keep the last.
fn route_lines() -> String {
    let mut routes: BTreeMap<(String, &'static str), Access> = BTreeMap::new();
    for group in documented_groups() {
        for (path, item) in &group.openapi.paths.paths {
            for (method, _) in operations(item) {
                let path = format!("{}{path}", group.prefix);
                let previous = routes.insert((path.clone(), method), group.access);
                assert!(
                    previous.is_none(),
                    "{method} {path} is registered by two route groups"
                );
            }
        }
    }
    let mut out = String::new();
    for ((path, method), access) in routes {
        out.push_str(&format!(
            "{method} {path} {access:?} {layers}\n",
            layers = layers(access)
        ));
    }
    out
}

#[test]
fn every_route_keeps_its_access() {
    let actual = route_lines();
    if std::env::var_os("UPDATE_ROUTE_ACCESS").is_some() {
        std::fs::write(SNAPSHOT, &actual).expect("write the route access snapshot");
        return;
    }
    let expected = std::fs::read_to_string(SNAPSHOT).expect("read the route access snapshot");
    assert!(
        actual == expected,
        "route access differs from tests/router/route_access.txt; review the change, then \
         rerun with UPDATE_ROUTE_ACCESS=1 to accept it:\n{}",
        diff(&expected, &actual)
    );
}

#[test]
fn no_route_is_registered_twice() {
    // `route_lines` panics on a duplicate; served groups merge into one
    // router, where a duplicate would panic at startup instead.
    let lines = route_lines();
    assert!(!lines.is_empty());
}

/// The lines only one side has, marked `-` (snapshot) and `+` (now).
///
/// # Arguments
///
/// * `expected` - The snapshot.
/// * `actual` - The current list.
///
/// # Returns
///
/// The differing lines.
fn diff(expected: &str, actual: &str) -> String {
    let old: Vec<&str> = expected.lines().collect();
    let new: Vec<&str> = actual.lines().collect();
    let mut out = String::new();
    for line in &old {
        if !new.contains(line) {
            out.push_str(&format!("- {line}\n"));
        }
    }
    for line in &new {
        if !old.contains(line) {
            out.push_str(&format!("+ {line}\n"));
        }
    }
    out
}
