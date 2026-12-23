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
//! `bookclerkd`'s tray and the desktop app's are both served from here; a
//! [`Look`] and a [`Menu`](menu::Menu) say how they differ. While a tray runs
//! only its check marks change ([`PanelItem::set_checked`]). A click only
//! hands over what it asks for ([`OnClick`]): the panel gets its reply at
//! once, and the app does the work elsewhere.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use bookclerk_config::task::{fail_pass, pass_span, spawn_service};
use futures::stream::{self, StreamExt as _};
use serde::Serialize;
use tokio::task::JoinHandle;
use tracing::Instrument as _;
use zbus::fdo;
use zbus::object_server::SignalEmitter;
use zbus::{ObjectPath, OwnedVariant, Str, Type, Variant};

use crate::menu::{self, NoEntry, Value};

/// Object path of the item, where every panel looks for it.
const ITEM_PATH: &str = "/StatusNotifierItem";
/// Object path of the item's menu.
const MENU_PATH: &str = "/MenuBar";
/// Bus name of the panel's watcher.
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
/// Name of the service that runs [`follow_watcher`], on its spans.
const WATCH_SERVICE: &str = "tray.panel_watch";
/// Revision of the menu's layout; it never changes, only check marks do.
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

/// How a tray icon looks, and what a left click on it does.
#[derive(Debug, Clone)]
pub struct Look<A> {
    /// The item's stable id, by which a desktop remembers how the person
    /// arranged their icons.
    pub id: &'static str,
    /// The icon.
    pub icon: Icon,
    /// The text below the name when the pointer rests on the icon; empty
    /// for none.
    pub description: &'static str,
    /// What a left click asks for.
    pub activate: A,
}

/// Told what each click asks for. It runs on the connection's own tasks, so
/// it must return at once.
pub type OnClick<A> = Arc<dyn Fn(A) + Send + Sync>;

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
struct Item<A> {
    /// How it looks and what a left click asks for.
    look: Look<A>,
    /// Where clicks go.
    on_click: OnClick<A>,
}

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl<A: Copy + Send + Sync + 'static> Item<A> {
    /// Left click.
    fn activate(&self, _x: i32, _y: i32) {
        (self.on_click)(self.look.activate);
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
    /// may take focus. It is not used: the browser is started through the
    /// desktop's own opener, and the desktop app's window is not a new one.
    fn provide_xdg_activation_token(&self, _token: &str) {}

    /// The kind of item.
    #[zbus(property)]
    fn category(&self) -> &'static str {
        "ApplicationStatus"
    }

    /// The item's stable id.
    #[zbus(property)]
    fn id(&self) -> &'static str {
        self.look.id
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
        vec![self.look.icon.clone()]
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
            description: self.look.description,
        }
    }
}

/// An entry's properties as the interface carries them.
type Properties = HashMap<&'static str, OwnedVariant>;

/// A node of the menu's layout as the interface carries it: its id, its
/// properties and its children, which are nodes themselves.
type Node = (i32, Properties, Vec<Variant<'static>>);

/// `value` as the interface carries it.
fn carried_value(value: Value) -> OwnedVariant {
    match value {
        Value::Text(text) => Str::from_static(text).into(),
        Value::Number(number) => number.into(),
    }
}

/// `all` as the interface carries it.
fn carried(all: menu::Properties) -> Properties {
    all.into_iter()
        .map(|(name, value)| (name, carried_value(value)))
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
struct Menu<A> {
    /// The entries.
    menu: menu::Menu<A>,
    /// Where clicks go.
    on_click: OnClick<A>,
}

impl<A: Copy + PartialEq> Menu<A> {
    /// Hands over what one event on an entry asks for.
    ///
    /// # Errors
    ///
    /// When `id` names nothing in the menu.
    fn on_event(&self, id: i32, event: &str) -> Result<(), NoEntry> {
        if let Some(action) = self.menu.event(id, event)? {
            (self.on_click)(action);
        }
        Ok(())
    }
}

#[zbus::interface(name = "com.canonical.dbusmenu")]
impl<A: Copy + PartialEq + Send + Sync + 'static> Menu<A> {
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
        self.menu
            .layout(parent_id, recursion_depth, &property_names)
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
        self.menu
            .group_properties(&ids, &property_names)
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
        self.menu
            .property(id, name)
            .map(carried_value)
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
        if self.menu.unknown([id]).is_empty() {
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
        (Vec::new(), self.menu.unknown(ids))
    }

    /// Entries look different now: those whose properties have new values,
    /// and those with properties back at their default (never any).
    ///
    /// # Errors
    ///
    /// When the signal cannot be sent.
    #[zbus(signal)]
    async fn items_properties_updated(
        emitter: &SignalEmitter<'_>,
        updated: Vec<(i32, Properties)>,
        removed: Vec<(i32, Vec<String>)>,
    ) -> zbus::Result<()>;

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

    /// Something that shows the registered items is there now.
    #[zbus(signal)]
    fn status_notifier_host_registered(&self) -> zbus::Result<()>;

    /// Something that showed the registered items is gone.
    #[zbus(signal)]
    fn status_notifier_host_unregistered(&self) -> zbus::Result<()>;
}

/// Builds the connection with the item and its menu served on it.
///
/// # Arguments
///
/// * `builder` - A builder for the bus to serve on.
/// * `look` - How the icon looks.
/// * `menu` - The menu.
/// * `on_click` - Where clicks go.
///
/// # Errors
///
/// When the bus cannot be reached.
async fn serve<A: Copy + PartialEq + Send + Sync + 'static>(
    builder: zbus::connection::Builder<'_>,
    look: Look<A>,
    menu: menu::Menu<A>,
    on_click: OnClick<A>,
) -> zbus::Result<zbus::Connection> {
    let item = Item {
        look,
        on_click: Arc::clone(&on_click),
    };
    builder
        .serve_at(ITEM_PATH, item)
        .serve_at(MENU_PATH, Menu { menu, on_click })
        .build()
        .await
}

/// The panel's watcher, seen from `conn`.
///
/// # Errors
///
/// When the bus cannot be reached.
async fn watcher(conn: &zbus::Connection) -> zbus::Result<StatusNotifierWatcherProxy<'static>> {
    // Reading every property to cache them is refused in some confined
    // sessions, and one read needs no cache.
    StatusNotifierWatcherProxy::builder(conn)
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await
}

/// Registers the item served as `name` with the panel.
///
/// # Returns
///
/// Whether anything shows the registered items.
///
/// # Errors
///
/// When there is no panel or it refuses the item.
async fn register(conn: &zbus::Connection, name: &str) -> anyhow::Result<bool> {
    let watcher = watcher(conn).await?;
    watcher
        .register_status_notifier_item(name)
        .await
        .map_err(|err| anyhow::anyhow!("no panel took the tray icon: {err}"))?;
    Ok(watcher.is_status_notifier_host_registered().await?)
}

/// What can change about who shows the icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    /// A new panel took the watcher's name and knows no items yet.
    NewWatcher,
    /// Nothing has the watcher's name any more.
    NoWatcher,
    /// Something that shows the watcher's items came or went.
    Host,
}

/// The changes a tray follows, in order.
type Changes = stream::BoxStream<'static, Change>;

/// Subscribes to what can change about who shows the icon. Subscribe before
/// the first [`register`], so that a panel that restarts right after it is
/// noticed.
///
/// # Returns
///
/// The changes from now on, for [`follow_watcher`].
///
/// # Errors
///
/// When the bus cannot be watched.
async fn watcher_changes(conn: &zbus::Connection) -> zbus::Result<Changes> {
    let owners = fdo::DBusProxy::new(conn)
        .await?
        .receive_name_owner_changed_with_args(&[(0, WATCHER)])
        .await?
        .filter_map(|change| async move {
            let args = change.args().ok()?;
            Some(if args.new_owner.is_some() {
                Change::NewWatcher
            } else {
                Change::NoWatcher
            })
        });
    let watcher = watcher(conn).await?;
    let came = watcher.receive_status_notifier_host_registered().await?;
    let went = watcher.receive_status_notifier_host_unregistered().await?;
    let hosts = stream::select(came.map(|_| Change::Host), went.map(|_| Change::Host));
    Ok(stream::select(owners.boxed(), hosts).boxed())
}

/// Keeps `shown` current as `changes` come in, and registers the item served
/// as `name` again each time a new panel takes the watcher's name, so that
/// the icon survives a panel restart. Runs until the connection ends.
async fn follow_watcher(
    conn: &zbus::Connection,
    name: &str,
    mut changes: Changes,
    shown: &AtomicBool,
) {
    while let Some(change) = changes.next().await {
        async {
            let now = match change {
                Change::NoWatcher => Ok(false),
                Change::NewWatcher => register(conn, name).await,
                Change::Host => host_registered(conn).await,
            };
            let now = now.unwrap_or_else(|err| {
                fail_pass();
                tracing::debug!(%err, "the panel does not show the tray icon");
                false
            });
            if shown.swap(now, Ordering::SeqCst) != now {
                tracing::info!(shown = now, "the desktop's tray came or went");
            }
        }
        .instrument(pass_span(WATCH_SERVICE))
        .await;
    }
}

/// Whether anything shows the items registered with the panel.
///
/// # Errors
///
/// When there is no panel.
async fn host_registered(conn: &zbus::Connection) -> anyhow::Result<bool> {
    let watcher = watcher(conn).await?;
    Ok(watcher.is_status_notifier_host_registered().await?)
}

/// A tray icon on the session bus. Dropping it takes the icon away once the
/// runtime has ended its task; [`Self::remove`] waits for that.
pub struct PanelItem<A> {
    /// The connection the icon and its menu are served on.
    conn: zbus::Connection,
    /// Whether the desktop shows the icon now.
    shown: Arc<AtomicBool>,
    /// The task that follows the panel.
    follow: JoinHandle<()>,
    /// The menu asks for these.
    actions: std::marker::PhantomData<fn() -> A>,
}

impl<A: Copy + PartialEq + Send + Sync + 'static> PanelItem<A> {
    /// Serves an icon with its menu and hands it to the desktop's panel. A
    /// desktop without a panel, or whose panel starts later, shows it once
    /// it has one; [`Self::is_shown`] says whether one does.
    ///
    /// Call it on the runtime that is to serve the icon.
    ///
    /// # Arguments
    ///
    /// * `look` - How the icon looks.
    /// * `menu` - The menu.
    /// * `on_click` - Where clicks go.
    ///
    /// # Errors
    ///
    /// When there is no session bus.
    pub async fn new(
        look: Look<A>,
        menu: menu::Menu<A>,
        on_click: OnClick<A>,
    ) -> anyhow::Result<Self> {
        Self::on(zbus::connection::Builder::session(), look, menu, on_click).await
    }

    /// [`Self::new`] on the bus that `builder` connects to.
    ///
    /// # Errors
    ///
    /// As [`Self::new`].
    pub(crate) async fn on(
        builder: zbus::connection::Builder<'_>,
        look: Look<A>,
        menu: menu::Menu<A>,
        on_click: OnClick<A>,
    ) -> anyhow::Result<Self> {
        let conn = serve(builder, look, menu, on_click).await?;
        let name = format!("org.kde.StatusNotifierItem-{}-1", std::process::id());
        conn.request_name(name.as_str()).await?;
        let changes = watcher_changes(&conn).await;
        let shown = register(&conn, &name).await.unwrap_or_else(|err| {
            tracing::debug!(%err, "nothing shows the tray icon yet");
            false
        });
        let shown = Arc::new(AtomicBool::new(shown));
        let follow = spawn_service(WATCH_SERVICE, {
            let (conn, shown) = (conn.clone(), Arc::clone(&shown));
            async move {
                match changes {
                    Ok(changes) => follow_watcher(&conn, &name, changes, &shown).await,
                    Err(err) => tracing::debug!(%err, "the tray does not follow panel restarts"),
                }
            }
        });
        Ok(Self {
            conn,
            shown,
            follow,
            actions: std::marker::PhantomData,
        })
    }

    /// Whether the desktop shows the icon now.
    #[must_use]
    pub fn is_shown(&self) -> bool {
        self.shown.load(Ordering::SeqCst)
    }

    /// Sets the check mark of the entry whose click asks for `action`, and
    /// tells the panel. It is told even when nothing changed, since some
    /// panels flip the mark by themselves on a click.
    ///
    /// # Errors
    ///
    /// When the panel cannot be told.
    pub async fn set_checked(&self, action: A, on: bool) -> anyhow::Result<()> {
        let served = self
            .conn
            .object_server()
            .interface::<_, Menu<A>>(MENU_PATH)
            .await?;
        let changed = served.get_mut().await.menu.set_checked(action, on);
        if let Some((id, all)) = changed {
            let updated = vec![(id, carried(all))];
            Menu::<A>::items_properties_updated(served.signal_emitter(), updated, Vec::new())
                .await?;
        }
        Ok(())
    }

    /// Takes the icon away.
    ///
    /// # Errors
    ///
    /// When the connection does not close cleanly.
    pub async fn remove(&self) -> anyhow::Result<()> {
        self.follow.abort();
        Ok(self.conn.clone().close().await?)
    }
}

impl<A> Drop for PanelItem<A> {
    fn drop(&mut self) {
        self.follow.abort();
    }
}

#[cfg(test)]
pub(crate) mod tests;
