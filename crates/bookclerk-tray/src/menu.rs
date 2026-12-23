//! A tray's menu, and how it answers a panel's requests.
//!
//! Any program on the session bus can send these requests, so the answers
//! are worked out here without D-Bus: the `tray_menu` fuzz target and the
//! replay test drive the same code as [`crate::sni`], which only carries
//! the arguments and the answers. No answer holds an entry twice, so a long
//! list of ids cannot make a long answer out of the menu.

use std::collections::BTreeMap;

/// The menu's root, the parent of every entry.
pub const ROOT_ID: i32 = 0;

/// What a click in the tray of `bookclerkd` asks for.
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

/// One line of a menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry<A> {
    /// A line that does something when clicked.
    Button {
        /// The text shown.
        label: &'static str,
        /// Icon theme name shown beside the text, or empty for none.
        icon_name: &'static str,
        /// What a click asks for.
        action: A,
    },
    /// A line with a check mark, for something that is on or off.
    Check {
        /// The text shown.
        label: &'static str,
        /// Whether the check mark is there. A click leaves it alone; the
        /// app changes it with [`Menu::set_checked`].
        checked: bool,
        /// What a click asks for.
        action: A,
    },
    /// A line between groups.
    Separator,
}

/// The menu's entries, top to bottom. An entry's id is its index plus one,
/// and stays the same: only check marks change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Menu<A> {
    /// The entries, in order.
    entries: Vec<Entry<A>>,
}

/// The menu of `bookclerkd`'s tray.
#[must_use]
pub fn daemon_menu() -> Menu<TrayAction> {
    Menu::new(vec![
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
    ])
}

/// The id of a request names nothing in the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoEntry;

/// The value of an entry's property.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Value {
    /// A text, such as a label.
    Text(&'static str),
    /// A number, such as the state of a check mark.
    Number(i32),
}

/// An entry's properties by name. One left out has its default value.
pub type Properties = BTreeMap<&'static str, Value>;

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

impl<A: Copy + PartialEq> Menu<A> {
    /// A menu of `entries`, top to bottom.
    #[must_use]
    pub fn new(entries: Vec<Entry<A>>) -> Self {
        Self { entries }
    }

    /// The menu's entries with their ids.
    fn entries(&self) -> impl Iterator<Item = (i32, &Entry<A>)> {
        (ROOT_ID + 1..).zip(&self.entries)
    }

    /// The entry with `id`, or `None` for the root and unknown ids.
    fn entry(&self, id: i32) -> Option<&Entry<A>> {
        self.entries()
            .find(|(at, _)| *at == id)
            .map(|(_, entry)| entry)
    }

    /// Sets the check mark of the entry whose click asks for `action`.
    ///
    /// # Returns
    ///
    /// The entry's id and its properties now, or `None` when no entry with
    /// a check mark asks for that.
    pub fn set_checked(&mut self, action: A, on: bool) -> Option<(i32, Properties)> {
        let id = (ROOT_ID + 1..)
            .zip(&mut self.entries)
            .find_map(|(id, entry)| match entry {
                Entry::Check {
                    checked, action: a, ..
                } if *a == action => {
                    *checked = on;
                    Some(id)
                }
                Entry::Check { .. } | Entry::Button { .. } | Entry::Separator => None,
            })?;
        Some((id, self.properties(id, &[])?))
    }

    /// The properties of the entry `id` that `wanted` names, or all of them
    /// when it is empty. `None` when there is no such entry.
    fn properties(&self, id: i32, wanted: &[String]) -> Option<Properties> {
        let mut all = Properties::new();
        if id == ROOT_ID {
            all.insert("children-display", Value::Text("submenu"));
        } else {
            match self.entry(id)? {
                Entry::Button {
                    label, icon_name, ..
                } => {
                    all.insert("label", Value::Text(label));
                    if !icon_name.is_empty() {
                        all.insert("icon-name", Value::Text(icon_name));
                    }
                }
                Entry::Check { label, checked, .. } => {
                    all.insert("label", Value::Text(label));
                    all.insert("toggle-type", Value::Text("checkmark"));
                    all.insert("toggle-state", Value::Number(i32::from(*checked)));
                }
                Entry::Separator => {
                    all.insert("type", Value::Text("separator"));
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
    /// * `depth` - Levels below it to include: none for zero, all when
    ///   negative.
    /// * `wanted` - Names of the properties to give; all when empty.
    ///
    /// # Errors
    ///
    /// When `parent` names nothing in the menu.
    pub fn layout(&self, parent: i32, depth: i32, wanted: &[String]) -> Result<Node, NoEntry> {
        let own = self.properties(parent, wanted).ok_or(NoEntry)?;
        let children = if parent == ROOT_ID && depth != 0 {
            self.entries()
                .filter_map(|(id, _)| {
                    Some(Node {
                        id,
                        properties: self.properties(id, wanted)?,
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
    #[must_use]
    pub fn group_properties(&self, ids: &[i32], wanted: &[String]) -> Vec<(i32, Properties)> {
        let whole: Vec<i32>;
        let ids = if ids.is_empty() {
            whole = std::iter::once(ROOT_ID)
                .chain(self.entries().map(|(id, _)| id))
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
            if let Some(all) = self.properties(id, wanted) {
                found.push((id, all));
            }
        }
        found
    }

    /// One property of one entry, or `None` when there is no such entry or
    /// it leaves the property at its default.
    #[must_use]
    pub fn property(&self, id: i32, name: &str) -> Option<Value> {
        self.properties(id, &[])?.remove(name)
    }

    /// What an event on an entry asks for; only a click on a line that does
    /// something asks for anything.
    ///
    /// # Errors
    ///
    /// When `id` names nothing in the menu.
    pub fn event(&self, id: i32, event: &str) -> Result<Option<A>, NoEntry> {
        match self.entry(id) {
            Some(Entry::Button { action, .. } | Entry::Check { action, .. })
                if event == "clicked" =>
            {
                Ok(Some(*action))
            }
            Some(Entry::Button { .. } | Entry::Check { .. } | Entry::Separator) => Ok(None),
            None if id == ROOT_ID => Ok(None),
            None => Err(NoEntry),
        }
    }

    /// The ids in `ids` that name nothing in the menu, in order.
    pub fn unknown(&self, ids: impl IntoIterator<Item = i32>) -> Vec<i32> {
        ids.into_iter()
            .filter(|id| *id != ROOT_ID && self.entry(*id).is_none())
            .collect()
    }
}
