//! Shared oracle for the `tray_menu` fuzz target and the `bookclerk-tray`
//! corpus replay test (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is the Linux tray's `com.canonical.dbusmenu` object, which
//! any program on the session bus can call. The invariants, restated here
//! from a table of the menu rather than read from the tray:
//!
//! - **Layout.** Answered exactly for the root (0) and the five entries.
//!   Only the root has children, all five in order, and only when the depth
//!   is not zero. Every node holds exactly the table's properties that were
//!   asked for, all of them when no name was given.
//! - **Group properties.** Every known id once, in the order first asked
//!   for, and the whole menu when no id was given.
//! - **One property.** The table's value, or nothing.
//! - **Events.** An unknown id is refused. Only the event spelled `clicked`,
//!   on a button, asks for anything, and then for that button's action.
//! - **Unknown ids.** Exactly the ids outside 0 to 5, in order.
//!
//! Input layout: the first byte is the number of ids (modulo 32), then four
//! little-endian bytes for each id (the input may end early), then the names,
//! one on each line. The first id is also the single request's id, the second
//! the depth, and the first name the property's or the event's name.

use bookclerk_tray::menu::{self, Node, Properties, TrayAction};

/// An entry's properties by name, and what a click on it asks for.
type Row = (&'static [(&'static str, &'static str)], Option<TrayAction>);

/// The menu by id.
const TABLE: [Row; 6] = [
    (&[("children-display", "submenu")], None),
    (&[("label", "Open Bookclerk")], Some(TrayAction::Open)),
    (&[("label", "Scan library")], Some(TrayAction::Scan)),
    (
        &[("label", "Copy sign-in link")],
        Some(TrayAction::CopySignInLink),
    ),
    (&[("type", "separator")], None),
    (
        &[("icon-name", "window-close"), ("label", "Hide tray")],
        Some(TrayAction::Hide),
    ),
];

/// The table's row for `id`.
fn row(id: i32) -> Option<&'static Row> {
    TABLE.get(usize::try_from(id).ok()?)
}

/// Asserts that `found` holds the properties of `id` that `names` asks for.
fn check_properties(id: i32, names: &[String], found: &Properties) {
    let expected: Vec<(&str, &str)> = row(id)
        .map(|(all, _)| *all)
        .unwrap_or_default()
        .iter()
        .copied()
        .filter(|(name, _)| names.is_empty() || names.iter().any(|want| want == name))
        .collect();
    let found: Vec<(&str, &str)> = found.iter().map(|(name, value)| (*name, *value)).collect();
    assert_eq!(found, expected, "properties of {id}");
}

/// Asserts that `node` is the entry `id` with `children` below it.
fn check_node(node: &Node, id: i32, names: &[String], children: &[i32]) {
    assert_eq!(node.id, id);
    check_properties(id, names, &node.properties);
    assert_eq!(node.children.len(), children.len(), "children of {id}");
    for (child, id) in node.children.iter().zip(children) {
        check_node(child, *id, names, &[]);
    }
}

/// Reads one input and checks every request it makes.
///
/// # Returns
///
/// Whether its first id names something in the menu.
pub fn check(data: &[u8]) -> bool {
    let (count, rest) = data.split_first().map_or((0, data), |(n, rest)| (*n, rest));
    let split = rest.len().min(usize::from(count % 32) * 4);
    let (ids, names) = rest.split_at(split);
    let ids: Vec<i32> = ids
        .as_chunks::<4>()
        .0
        .iter()
        .map(|bytes| i32::from_le_bytes(*bytes))
        .collect();
    let names: Vec<String> = String::from_utf8_lossy(names)
        .lines()
        .map(str::to_owned)
        .collect();
    let first = ids.first().copied().unwrap_or_default();
    let depth = ids.get(1).copied().unwrap_or(-1);
    let name = names.first().map_or("", String::as_str);

    match menu::layout(first, depth, &names) {
        Ok(node) => {
            assert!(row(first).is_some(), "a layout of unknown {first}");
            let children: &[i32] = if first == 0 && depth != 0 {
                &[1, 2, 3, 4, 5]
            } else {
                &[]
            };
            check_node(&node, first, &names, children);
        }
        Err(menu::NoEntry) => assert!(row(first).is_none(), "no layout of {first}"),
    }

    let mut asked: Vec<i32> = Vec::new();
    let whole = [0, 1, 2, 3, 4, 5];
    for id in if ids.is_empty() { &whole[..] } else { &ids } {
        if row(*id).is_some() && !asked.contains(id) {
            asked.push(*id);
        }
    }
    let group = menu::group_properties(&ids, &names);
    assert_eq!(group.iter().map(|(id, _)| *id).collect::<Vec<_>>(), asked);
    for (id, found) in &group {
        check_properties(*id, &names, found);
    }

    let value = row(first)
        .and_then(|(all, _)| all.iter().find(|(key, _)| *key == name))
        .map(|(_, value)| *value);
    assert_eq!(menu::property(first, name), value);

    for id in &ids {
        for event in [name, "clicked"] {
            let expected = row(*id)
                .map(|(_, action)| action.filter(|_| event == "clicked"))
                .ok_or(menu::NoEntry);
            assert_eq!(menu::event(*id, event), expected, "{event} on {id}");
        }
    }

    let unknown: Vec<i32> = ids
        .iter()
        .copied()
        .filter(|id| !(0..=5).contains(id))
        .collect();
    assert_eq!(menu::unknown(ids.iter().copied()), unknown);
    row(first).is_some()
}
