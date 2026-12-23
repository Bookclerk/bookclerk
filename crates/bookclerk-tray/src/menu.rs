//! The tray menu, and how it answers a panel's requests.
//!
//! Any program on the session bus can send these requests, so the answers
//! are worked out here without D-Bus: the `tray_menu` fuzz target and the
//! replay test drive the same code as `sni`, which only carries the
//! arguments and the answers. No answer holds an entry twice, so a long
//! list of ids cannot make a long answer out of the menu.

use std::collections::BTreeMap;

/// The menu's root, the parent of every entry.
pub const ROOT_ID: i32 = 0;

/// What a click in the tray asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    /// Open the web UI in the browser.
    Open,
    /// Start a library scan.
    Scan,
    /// Copy a one-time sign-in link.
    CopySignInLink,
    /// Take the tray icon away; the daemon keeps running.
    Hide,
}

/// One line of the menu.
enum Entry {
    /// A line that does something when clicked.
    Button {
        /// The text shown.
        label: &'static str,
        /// Icon theme name shown beside the text, or empty for none.
        icon_name: &'static str,
        /// What a click asks for.
        action: TrayAction,
    },
    /// A line between groups.
    Separator,
}

/// The menu, top to bottom. An entry's id is its index plus one.
const MENU: &[Entry] = &[
    Entry::Button {
        label: "Open Bookclerk",
        icon_name: "",
        action: TrayAction::Open,
    },
    Entry::Button {
        label: "Scan library",
        icon_name: "",
        action: TrayAction::Scan,
    },
    Entry::Button {
        label: "Copy sign-in link",
        icon_name: "",
        action: TrayAction::CopySignInLink,
    },
    Entry::Separator,
    Entry::Button {
        label: "Hide tray",
        icon_name: "window-close",
        action: TrayAction::Hide,
    },
];

/// The menu's entries with their ids.
fn entries() -> impl Iterator<Item = (i32, &'static Entry)> {
    (ROOT_ID + 1..).zip(MENU)
}

/// The entry with `id`, or `None` for the root and unknown ids.
fn entry(id: i32) -> Option<&'static Entry> {
    entries().find(|(at, _)| *at == id).map(|(_, entry)| entry)
}

/// The id of a request names nothing in the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoEntry;

/// An entry's properties by name. One left out has its default value.
pub type Properties = BTreeMap<&'static str, &'static str>;

/// An entry in a layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    /// The entry's id.
    pub id: i32,
    /// The properties asked for that are not at their default.
    pub properties: Properties,
    /// The entries below it, when asked for.
    pub children: Vec<Node>,
}

/// The properties of the entry `id` that `wanted` names, or all of them
/// when it is empty. `None` when there is no such entry.
fn properties(id: i32, wanted: &[String]) -> Option<Properties> {
    let mut all = Properties::new();
    if id == ROOT_ID {
        all.insert("children-display", "submenu");
    } else {
        match entry(id)? {
            Entry::Button {
                label, icon_name, ..
            } => {
                all.insert("label", label);
                if !icon_name.is_empty() {
                    all.insert("icon-name", icon_name);
                }
            }
            Entry::Separator => {
                all.insert("type", "separator");
            }
        }
    }
    if !wanted.is_empty() {
        all.retain(|name, _| wanted.iter().any(|want| want == name));
    }
    Some(all)
}

/// The layout from one entry down.
///
/// # Arguments
///
/// * `parent` - The entry to start at; [`ROOT_ID`] for the whole menu.
/// * `depth` - Levels below it to include: none for zero, all when negative.
/// * `wanted` - Names of the properties to give; all when empty.
///
/// # Errors
///
/// When `parent` names nothing in the menu.
pub fn layout(parent: i32, depth: i32, wanted: &[String]) -> Result<Node, NoEntry> {
    let own = properties(parent, wanted).ok_or(NoEntry)?;
    let children = if parent == ROOT_ID && depth != 0 {
        entries()
            .filter_map(|(id, _)| {
                Some(Node {
                    id,
                    properties: properties(id, wanted)?,
                    children: Vec::new(),
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    Ok(Node {
        id: parent,
        properties: own,
        children,
    })
}

/// The properties of several entries.
///
/// # Arguments
///
/// * `ids` - The entries; the root and every entry when empty.
/// * `wanted` - Names of the properties to give; all when empty.
///
/// # Returns
///
/// Each known entry once, in the order first asked for.
pub fn group_properties(ids: &[i32], wanted: &[String]) -> Vec<(i32, Properties)> {
    let whole: Vec<i32>;
    let ids = if ids.is_empty() {
        whole = std::iter::once(ROOT_ID)
            .chain(entries().map(|(id, _)| id))
            .collect();
        &whole
    } else {
        ids
    };
    let mut found: Vec<(i32, Properties)> = Vec::new();
    for &id in ids {
        if found.iter().any(|(seen, _)| *seen == id) {
            continue;
        }
        if let Some(all) = properties(id, wanted) {
            found.push((id, all));
        }
    }
    found
}

/// One property of one entry, or `None` when there is no such entry or it
/// leaves the property at its default.
pub fn property(id: i32, name: &str) -> Option<&'static str> {
    properties(id, &[])?.remove(name)
}

/// What an event on an entry asks for; only a click on a button asks for
/// anything.
///
/// # Errors
///
/// When `id` names nothing in the menu.
pub fn event(id: i32, event: &str) -> Result<Option<TrayAction>, NoEntry> {
    match entry(id) {
        Some(Entry::Button { action, .. }) if event == "clicked" => Ok(Some(*action)),
        Some(Entry::Button { .. } | Entry::Separator) => Ok(None),
        None if id == ROOT_ID => Ok(None),
        None => Err(NoEntry),
    }
}

/// The ids in `ids` that name nothing in the menu, in order.
pub fn unknown(ids: impl IntoIterator<Item = i32>) -> Vec<i32> {
    ids.into_iter()
        .filter(|id| *id != ROOT_ID && entry(*id).is_none())
        .collect()
}
