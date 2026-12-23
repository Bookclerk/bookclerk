//! A StatusNotifierItem and its menu, served on the session D-Bus.
//!
//! Desktops show a tray icon through three interfaces:
//!
//! - `org.kde.StatusNotifierItem` ([`Item`]) is the icon, its tooltip and
//!   what a left click does.
//! - `com.canonical.dbusmenu` ([`Menu`]) is the menu, which the panel draws
//!   itself from the layout served here. [`crate::menu`] works out the
//!   answers.
//! - `org.kde.StatusNotifierWatcher` belongs to the panel. The tray
//!   registers with it ([`register`]), and again whenever a new panel takes
//!   the name ([`follow_watcher`]).
//!
//! The icon and the menu never change while the tray runs, so none of the
//! interfaces' change signals are sent. A click only queues a [`TrayAction`]:
//! the panel gets its reply at once, and the tray's own thread does the work.

use std::collections::HashMap;
use std::sync::mpsc::Sender;

use bookclerk_config::task::{fail_pass, pass_span};
use futures::StreamExt as _;
use serde::Serialize;
use tracing::Instrument as _;
use zbus::fdo;
use zbus::{ObjectPath, OwnedVariant, Str, Type, Variant};

use crate::menu::{self, NoEntry, TrayAction};

/// Object path of the item, where every panel looks for it.
const ITEM_PATH: &str = "/StatusNotifierItem";
/// Object path of the item's menu.
const MENU_PATH: &str = "/MenuBar";
/// Bus name of the panel's watcher.
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
/// Name of the service that runs [`follow_watcher`], on its spans.
pub const WATCH_SERVICE: &str = "tray.panel_watch";
/// Revision of the menu's layout; it never changes.
const LAYOUT_REVISION: u32 = 1;

/// An icon as the interface carries it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct Icon {
    /// Width in pixels.
    pub width: i32,
    /// Height in pixels.
    pub height: i32,
    /// Four bytes for each pixel, row by row: alpha, red, green, blue.
    pub argb: Vec<u8>,
}

/// The tooltip as the interface carries it.
#[derive(Debug, Clone, Serialize, Type)]
struct ToolTip {
    /// Icon theme name; empty for none.
    icon_name: &'static str,
    /// Icon pixmaps; empty for none.
    icon_pixmap: Vec<Icon>,
    /// The first line.
    title: &'static str,
    /// The text below it.
    description: &'static str,
}

/// The `org.kde.StatusNotifierItem` object.
struct Item {
    /// The icon shown in the panel.
    icon: Icon,
    /// Where clicks go.
    actions: Sender<TrayAction>,
}

/// Queues `action` for the tray's thread. A tray that is shutting down no
/// longer listens, and then the click has nothing left to do.
fn queue(actions: &Sender<TrayAction>, action: TrayAction) {
    let _ = actions.send(action);
}

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl Item {
    /// Left click: opens the web UI.
    fn activate(&self, _x: i32, _y: i32) {
        queue(&self.actions, TrayAction::Open);
    }

    /// Middle click: does nothing.
    fn secondary_activate(&self, _x: i32, _y: i32) {}

    /// The wheel: does nothing.
    fn scroll(&self, _delta: i32, _orientation: &str) {}

    /// A request to draw the menu itself, which the panel does from
    /// [`Menu`] instead.
    ///
    /// # Errors
    ///
    /// Always, which tells the panel to use the menu object.
    fn context_menu(&self, _x: i32, _y: i32) -> fdo::Result<()> {
        Err(fdo::Error::UnknownMethod(
            "the menu is served at Menu".into(),
        ))
    }

    /// The token Plasma hands over before a click so that the next window
    /// may take focus. The browser is started through the desktop's own
    /// opener, so it is not needed.
    fn provide_xdg_activation_token(&self, _token: &str) {}

    /// The kind of item.
    #[zbus(property)]
    fn category(&self) -> &'static str {
        "ApplicationStatus"
    }

    /// The item's stable id.
    #[zbus(property)]
    fn id(&self) -> &'static str {
        "bookclerk"
    }

    /// The name shown for the item.
    #[zbus(property)]
    fn title(&self) -> &'static str {
        "Bookclerk"
    }

    /// Always shown.
    #[zbus(property)]
    fn status(&self) -> &'static str {
        "Active"
    }

    /// No window belongs to the item.
    #[zbus(property)]
    fn window_id(&self) -> i32 {
        0
    }

    /// No icon theme folder of our own.
    #[zbus(property)]
    fn icon_theme_path(&self) -> &'static str {
        ""
    }

    /// Where the menu is.
    #[zbus(property)]
    fn menu(&self) -> ObjectPath<'static> {
        ObjectPath::from_static_str_unchecked(MENU_PATH)
    }

    /// A left click is an action, not the menu.
    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    /// No theme icon: the pixmap is used.
    #[zbus(property)]
    fn icon_name(&self) -> &'static str {
        ""
    }

    /// The icon.
    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<Icon> {
        vec![self.icon.clone()]
    }

    /// No overlay.
    #[zbus(property)]
    fn overlay_icon_name(&self) -> &'static str {
        ""
    }

    /// No overlay.
    #[zbus(property)]
    fn overlay_icon_pixmap(&self) -> Vec<Icon> {
        Vec::new()
    }

    /// The item never asks for attention.
    #[zbus(property)]
    fn attention_icon_name(&self) -> &'static str {
        ""
    }

    /// The item never asks for attention.
    #[zbus(property)]
    fn attention_icon_pixmap(&self) -> Vec<Icon> {
        Vec::new()
    }

    /// The item never asks for attention.
    #[zbus(property)]
    fn attention_movie_name(&self) -> &'static str {
        ""
    }

    /// What hovering shows.
    #[zbus(property)]
    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            icon_name: "",
            icon_pixmap: Vec::new(),
            title: "Bookclerk",
            description: "Open the library web UI in your browser",
        }
    }
}

/// An entry's properties as the interface carries them.
type Properties = HashMap<&'static str, OwnedVariant>;

/// A node of the menu's layout as the interface carries it: its id, its
/// properties and its children, which are nodes themselves.
type Node = (i32, Properties, Vec<Variant<'static>>);

/// `all` as the interface carries it.
fn carried(all: menu::Properties) -> Properties {
    all.into_iter()
        .map(|(name, value)| (name, Str::from_static(value).into()))
        .collect()
}

/// `node` and everything below it as the interface carries it.
fn carried_node(node: menu::Node) -> Node {
    let children = node
        .children
        .into_iter()
        .map(|child| Variant::from(carried_node(child)))
        .collect();
    (node.id, carried(node.properties), children)
}

/// The error for an id that names no entry.
fn no_entry(_: NoEntry) -> fdo::Error {
    fdo::Error::InvalidArgs("no such menu entry".into())
}

/// The `com.canonical.dbusmenu` object.
struct Menu {
    /// Where clicks go.
    actions: Sender<TrayAction>,
}

impl Menu {
    /// Queues what one event on an entry asks for.
    ///
    /// # Errors
    ///
    /// When `id` names nothing in the menu.
    fn on_event(&self, id: i32, event: &str) -> Result<(), NoEntry> {
        if let Some(action) = menu::event(id, event)? {
            queue(&self.actions, action);
        }
        Ok(())
    }
}

#[zbus::interface(name = "com.canonical.dbusmenu")]
impl Menu {
    /// The menu's revision and the layout below an entry.
    ///
    /// # Errors
    ///
    /// When `parent_id` names nothing in the menu.
    fn get_layout(
        &self,
        parent_id: i32,
        recursion_depth: i32,
        property_names: Vec<String>,
    ) -> fdo::Result<(u32, Node)> {
        menu::layout(parent_id, recursion_depth, &property_names)
            .map(|node| (LAYOUT_REVISION, carried_node(node)))
            .map_err(no_entry)
    }

    /// The properties of several entries; all of them when `ids` is empty.
    /// Unknown ids are left out and repeated ones answered once.
    fn get_group_properties(
        &self,
        ids: Vec<i32>,
        property_names: Vec<String>,
    ) -> Vec<(i32, Properties)> {
        menu::group_properties(&ids, &property_names)
            .into_iter()
            .map(|(id, all)| (id, carried(all)))
            .collect()
    }

    /// One property of one entry.
    ///
    /// # Errors
    ///
    /// When there is no such entry, or it leaves the property at its
    /// default.
    fn get_property(&self, id: i32, name: &str) -> fdo::Result<OwnedVariant> {
        menu::property(id, name)
            .map(|value| Str::from_static(value).into())
            .ok_or_else(|| fdo::Error::InvalidArgs("no such menu entry or property".into()))
    }

    /// Something happened to an entry, such as a click.
    ///
    /// # Errors
    ///
    /// When `id` names nothing in the menu.
    fn event(
        &self,
        id: i32,
        event_id: &str,
        _data: Variant<'_>,
        _timestamp: u32,
    ) -> fdo::Result<()> {
        self.on_event(id, event_id).map_err(no_entry)
    }

    /// Several events at once.
    ///
    /// # Returns
    ///
    /// The ids that name nothing in the menu.
    ///
    /// # Errors
    ///
    /// When none of them does.
    fn event_group(&self, events: Vec<(i32, String, OwnedVariant, u32)>) -> fdo::Result<Vec<i32>> {
        let mut missing = Vec::new();
        for (id, event, _, _) in &events {
            if self.on_event(*id, event).is_err() {
                missing.push(*id);
            }
        }
        if missing.len() == events.len() {
            return Err(no_entry(NoEntry));
        }
        Ok(missing)
    }

    /// The panel is about to show an entry's children.
    ///
    /// # Returns
    ///
    /// Whether the layout changed since it was read: never.
    ///
    /// # Errors
    ///
    /// When `id` names nothing in the menu.
    fn about_to_show(&self, id: i32) -> fdo::Result<bool> {
        if menu::unknown([id]).is_empty() {
            Ok(false)
        } else {
            Err(no_entry(NoEntry))
        }
    }

    /// The panel is about to show several entries' children.
    ///
    /// # Returns
    ///
    /// The ids whose layout changed (never any) and the ids that name
    /// nothing in the menu.
    fn about_to_show_group(&self, ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        (Vec::new(), menu::unknown(ids))
    }

    /// The interface's version.
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    /// Left to right.
    #[zbus(property)]
    fn text_direction(&self) -> &'static str {
        "ltr"
    }

    /// The menu never asks for attention.
    #[zbus(property)]
    fn status(&self) -> &'static str {
        "normal"
    }

    /// No icon theme folder of our own.
    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }
}

/// The panel's side: where items register.
#[zbus::proxy(
    interface = "org.kde.StatusNotifierWatcher",
    default_service = "org.kde.StatusNotifierWatcher",
    default_path = "/StatusNotifierWatcher"
)]
trait StatusNotifierWatcher {
    /// Shows the item that `service` (a bus name) serves.
    fn register_status_notifier_item(&self, service: &str) -> zbus::Result<()>;

    /// Whether anything shows the registered items.
    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> zbus::Result<bool>;
}

/// Builds the connection with the item and its menu served on it.
///
/// # Arguments
///
/// * `builder` - A builder for the bus to serve on.
/// * `icon` - The icon to show.
/// * `actions` - Where clicks go.
///
/// # Errors
///
/// When the bus cannot be reached.
pub async fn serve(
    builder: zbus::connection::Builder<'_>,
    icon: Icon,
    actions: Sender<TrayAction>,
) -> zbus::Result<zbus::Connection> {
    builder
        .serve_at(
            ITEM_PATH,
            Item {
                icon,
                actions: actions.clone(),
            },
        )
        .serve_at(MENU_PATH, Menu { actions })
        .build()
        .await
}

/// Registers the item served as `name` with the panel.
///
/// # Errors
///
/// When there is no panel, it refuses the item, or nothing would show it.
pub async fn register(conn: &zbus::Connection, name: &str) -> anyhow::Result<()> {
    // Reading every property to cache them is refused in some confined
    // sessions, and one read needs no cache.
    let watcher = StatusNotifierWatcherProxy::builder(conn)
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await?;
    watcher
        .register_status_notifier_item(name)
        .await
        .map_err(|err| anyhow::anyhow!("no panel took the tray icon: {err}"))?;
    if !watcher.is_status_notifier_host_registered().await? {
        anyhow::bail!("nothing on this desktop shows tray icons");
    }
    Ok(())
}

/// Subscribes to changes of the watcher's owner. Subscribe before the first
/// [`register`], so that a panel that restarts right after it is noticed.
///
/// # Returns
///
/// The changes from now on, for [`follow_watcher`].
///
/// # Errors
///
/// When the bus cannot be watched.
pub async fn watcher_changes(conn: &zbus::Connection) -> zbus::Result<fdo::NameOwnerChangedStream> {
    fdo::DBusProxy::new(conn)
        .await?
        .receive_name_owner_changed_with_args(&[(0, WATCHER)])
        .await
}

/// Registers the item served as `name` again each time `changes` has a new
/// panel take the watcher's name, so that the icon survives a panel restart.
/// Runs until the connection ends.
pub async fn follow_watcher(
    conn: &zbus::Connection,
    name: &str,
    mut changes: fdo::NameOwnerChangedStream,
) {
    while let Some(change) = changes.next().await {
        let has_owner = change.args().is_ok_and(|args| args.new_owner.is_some());
        if has_owner {
            async {
                if let Err(err) = register(conn, name).await {
                    fail_pass();
                    tracing::debug!(%err, "the new panel did not take the tray icon");
                }
            }
            .instrument(pass_span(WATCH_SERVICE))
            .await;
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
