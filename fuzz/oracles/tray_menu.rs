//! Shared oracle for the `tray_menu` fuzz target and the `bookclerk-tray`
//! corpus replay test (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is the Linux tray's `com.canonical.dbusmenu` object, which
//! any program on the session bus can call. The invariants, restated here
//! from a table of each menu rather than read from the tray. Every input is
//! asked of two menus with five entries each: the daemon's, and one with
//! check marks like the desktop app's, before and after one changes.
//!
//! - **Layout.** Answered exactly for the root (0) and the five entries.
//!   Only the root has children, all five in order, and only when the depth
//!   is not zero. Every node holds exactly the table's properties that were
//!   asked for, all of them when no name was given.
//! - **Group properties.** Every known id once, in the order first asked
//!   for, and the whole menu when no id was given.
//! - **One property.** The table's value, or nothing.
//! - **Events.** An unknown id is refused. Only the event spelled `clicked`,
//!   on a line that does something, asks for anything, and then for that
//!   line's action. No event moves a check mark; only the app does.
//! - **Unknown ids.** Exactly the ids outside 0 to 5, in order.
//!
//! Input layout: the first byte is the number of ids (modulo 32), then four
//! little-endian bytes for each id (the input may end early), then the names,
//! one on each line. The first id is also the single request's id, the second
//! the depth, and the first name the property's or the event's name.

use bookclerk_tray::menu::{self, Entry, Menu, Node, Properties, TrayAction, Value};

use Value::{Number, Text};

/// An entry's properties by name, and what a click on it asks for.
type Row<A> = (&'static [(&'static str, Value)], Option<A>);

/// A menu by id, the root first.
type Table<A> = [Row<A>; 6];

/// The daemon's menu.
const DAEMON: Table<TrayAction> = [
    (&[("children-display", Text("submenu"))], None),
    (&[("label", Text("Open Bookclerk"))], Some(TrayAction::Open)),
    (&[("label", Text("Scan library"))], Some(TrayAction::Scan)),
    (
        &[("label", Text("Copy sign-in link"))],
        Some(TrayAction::CopySignInLink),
    ),
    (&[("type", Text("separator"))], None),
    (
        &[
            ("icon-name", Text("window-close")),
            ("label", Text("Hide tray")),
        ],
        Some(TrayAction::Hide),
    ),
];

/// The menu with check marks, whose actions are the entries' ids. The first
/// mark is off and the second on.
const MARKED: Table<i32> = [
    (&[("children-display", Text("submenu"))], None),
    (
        &[
            ("label", Text("First")),
            ("toggle-state", Number(0)),
            ("toggle-type", Text("checkmark")),
        ],
        Some(1),
    ),
    (&[("type", Text("separator"))], None),
    (
        &[
            ("label", Text("Second")),
            ("toggle-state", Number(1)),
            ("toggle-type", Text("checkmark")),
        ],
        Some(3),
    ),
    (&[("type", Text("separator"))], None),
    (&[("label", Text("Last"))], Some(5)),
];

/// [`MARKED`] with the first mark on as well.
const MARKED_AFTER: Table<i32> = {
    let mut table = MARKED;
    table[1] = (
        &[
            ("label", Text("First")),
            ("toggle-state", Number(1)),
            ("toggle-type", Text("checkmark")),
        ],
        Some(1),
    );
    table
};

/// The menu that [`MARKED`] restates.
fn marked_menu() -> Menu<i32> {
    Menu::new(vec![
        Entry::Check {
            label: "First",
            checked: false,
            action: 1,
        },
        Entry::Separator,
        Entry::Check {
            label: "Second",
            checked: true,
            action: 3,
        },
        Entry::Separator,
        Entry::Button {
            label: "Last",
            icon_name: "",
            action: 5,
        },
    ])
}

/// The table's row for `id`.
fn row<A>(table: &Table<A>, id: i32) -> Option<&Row<A>> {
    table.get(usize::try_from(id).ok()?)
}

/// Asserts that `found` holds the properties of `id` that `names` asks for.
fn check_properties<A>(table: &Table<A>, id: i32, names: &[String], found: &Properties) {
    let expected: Vec<(&str, Value)> = row(table, id)
        .map(|(all, _)| *all)
        .unwrap_or_default()
        .iter()
        .copied()
        .filter(|(name, _)| names.is_empty() || names.iter().any(|want| want == name))
        .collect();
    let found: Vec<(&str, Value)> = found.iter().map(|(name, value)| (*name, *value)).collect();
    assert_eq!(found, expected, "properties of {id}");
}

/// Asserts that `node` is the entry `id` with `children` below it.
fn check_node<A>(table: &Table<A>, node: &Node, id: i32, names: &[String], children: &[i32]) {
    assert_eq!(node.id, id);
    check_properties(table, id, names, &node.properties);
    assert_eq!(node.children.len(), children.len(), "children of {id}");
    for (child, id) in node.children.iter().zip(children) {
        check_node(table, child, *id, names, &[]);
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
    check_menu(&menu::daemon_menu(), &DAEMON, &ids, &names);
    let mut marked = marked_menu();
    check_menu(&marked, &MARKED, &ids, &names);
    let (id, now) = marked
        .set_checked(1, true)
        .unwrap_or_else(|| panic!("no mark to set"));
    assert_eq!(id, 1);
    check_properties(&MARKED_AFTER, id, &[], &now);
    // A line without a mark has none to set.
    assert_eq!(marked.set_checked(5, true), None);
    check_menu(&marked, &MARKED_AFTER, &ids, &names);
    row(&DAEMON, ids.first().copied().unwrap_or_default()).is_some()
}

/// Checks every request that `ids` and `names` make of `menu`, which
/// `table` restates.
fn check_menu<A>(menu: &Menu<A>, table: &Table<A>, ids: &[i32], names: &[String])
where
    A: Copy + PartialEq + std::fmt::Debug,
{
    let first = ids.first().copied().unwrap_or_default();
    let depth = ids.get(1).copied().unwrap_or(-1);
    let name = names.first().map_or("", String::as_str);

    match menu.layout(first, depth, names) {
        Ok(node) => {
            assert!(row(table, first).is_some(), "a layout of unknown {first}");
            let children: &[i32] = if first == 0 && depth != 0 {
                &[1, 2, 3, 4, 5]
            } else {
                &[]
            };
            check_node(table, &node, first, names, children);
        }
        Err(menu::NoEntry) => assert!(row(table, first).is_none(), "no layout of {first}"),
    }

    let mut asked: Vec<i32> = Vec::new();
    let whole = [0, 1, 2, 3, 4, 5];
    for id in if ids.is_empty() { &whole[..] } else { ids } {
        if row(table, *id).is_some() && !asked.contains(id) {
            asked.push(*id);
        }
    }
    let group = menu.group_properties(ids, names);
    assert_eq!(group.iter().map(|(id, _)| *id).collect::<Vec<_>>(), asked);
    for (id, found) in &group {
        check_properties(table, *id, names, found);
    }

    let value = row(table, first)
        .and_then(|(all, _)| all.iter().find(|(key, _)| *key == name))
        .map(|(_, value)| *value);
    assert_eq!(menu.property(first, name), value);

    for id in ids {
        for event in [name, "clicked"] {
            let expected = row(table, *id)
                .map(|(_, action)| action.filter(|_| event == "clicked"))
                .ok_or(menu::NoEntry);
            assert_eq!(menu.event(*id, event), expected, "{event} on {id}");
        }
    }

    let unknown: Vec<i32> = ids
        .iter()
        .copied()
        .filter(|id| !(0..=5).contains(id))
        .collect();
    assert_eq!(menu.unknown(ids.iter().copied()), unknown);
}
