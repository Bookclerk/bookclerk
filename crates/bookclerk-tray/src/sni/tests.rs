//! The tray against a stand-in panel at the other end of a socket pair.

use std::collections::HashMap;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};

use zbus::connection::Builder;
use zbus::OwnedObjectPath;

use super::*;
use crate::menu::{Entry, TrayAction};

/// An icon as a panel reads it: width, height and ARGB bytes.
type Pixmap = (i32, i32, Vec<u8>);

/// A menu node as a panel reads it.
type ReadNode = (i32, HashMap<String, OwnedVariant>, Vec<OwnedVariant>);

/// What `ItemsPropertiesUpdated` carries: the entries with new values, and
/// the ones with properties back at their default.
type Updated = (
    Vec<(i32, HashMap<String, OwnedVariant>)>,
    Vec<(i32, Vec<String>)>,
);

/// A stand-in for the panel's watcher.
struct FakeWatcher {
    /// The names registered so far.
    registered: Arc<Mutex<Vec<String>>>,
    /// Whether anything shows the items.
    has_host: bool,
}

#[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
impl FakeWatcher {
    /// Records the item's name.
    fn register_status_notifier_item(&self, service: &str) {
        self.registered.lock().unwrap().push(service.to_string());
    }

    /// Whether anything shows the items.
    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> bool {
        self.has_host
    }
}

/// The bus's own name for the panel's connection.
const PANEL: &str = ":1.1";

/// A stand-in for the bus itself.
struct FakeBus;

#[zbus::interface(name = "org.freedesktop.DBus")]
impl FakeBus {
    /// The bus owns its own name, and the panel ([`PANEL`]) the watcher's.
    fn get_name_owner(&self, name: &str) -> String {
        if name == WATCHER {
            PANEL.to_string()
        } else {
            name.to_string()
        }
    }
}

/// The tray and the panel, connected.
struct Pair {
    /// The tray's end.
    tray: zbus::Connection,
    /// The panel's end.
    panel: zbus::Connection,
    /// The clicks the tray queued.
    clicks: Receiver<TrayAction>,
    /// The names registered with the panel.
    registered: Arc<Mutex<Vec<String>>>,
}

/// Serves a panel at one end of a socket pair.
///
/// # Returns
///
/// The panel's connection and the names registered with it.
pub(crate) async fn panel(
    stream: UnixStream,
    has_host: bool,
) -> (zbus::Connection, Arc<Mutex<Vec<String>>>) {
    let registered = Arc::new(Mutex::new(Vec::new()));
    let watcher = FakeWatcher {
        registered: Arc::clone(&registered),
        has_host,
    };
    let panel = Builder::unix_stream(stream)
        .server(zbus::Guid::generate())
        .p2p()
        .serve_at("/StatusNotifierWatcher", watcher)
        .serve_at("/org/freedesktop/DBus", FakeBus)
        .build()
        .await
        .unwrap();
    (panel, registered)
}

/// How the daemon's icon looks.
fn look() -> Look<TrayAction> {
    Look {
        id: "bookclerk",
        icon: crate::icon::tray_icon(),
        description: "",
        activate: TrayAction::Open,
    }
}

/// Serves the tray at one end of a socket pair and a panel at the other.
async fn connect(has_host: bool) -> Pair {
    let (ours, theirs) = UnixStream::pair().unwrap();
    let (actions, clicks) = mpsc::channel();
    let tray = serve(
        Builder::unix_stream(ours).p2p(),
        look(),
        menu::daemon_menu(),
        Arc::new(move |action| {
            let _ = actions.send(action);
        }),
    );
    let (tray, (panel, registered)) = tokio::join!(tray, panel(theirs, has_host));
    Pair {
        tray: tray.unwrap(),
        panel,
        clicks,
        registered,
    }
}

impl Pair {
    /// The panel's proxy for the item.
    async fn item(&self) -> zbus::Proxy<'static> {
        proxy(&self.panel, ITEM_PATH, "org.kde.StatusNotifierItem").await
    }

    /// The panel's proxy for the menu.
    async fn menu(&self) -> zbus::Proxy<'static> {
        proxy(&self.panel, MENU_PATH, "com.canonical.dbusmenu").await
    }
}

/// The bus name this process's tray takes.
pub(crate) fn item_name() -> String {
    format!("org.kde.StatusNotifierItem-{}-1", std::process::id())
}

/// A proxy for the tray's object at `path`.
pub(crate) async fn proxy(
    conn: &zbus::Connection,
    path: &'static str,
    interface: &'static str,
) -> zbus::Proxy<'static> {
    zbus::Proxy::new(conn, item_name(), path, interface)
        .await
        .unwrap()
}

/// The text of a menu property.
fn text(node: &ReadNode, name: &str) -> Option<String> {
    node.1
        .get(name)
        .map(|value| String::try_from(value.clone()).unwrap())
}

#[tokio::test]
async fn the_panel_reads_the_icon_and_the_menus_place() {
    let pair = connect(true).await;
    let item = pair.item().await;
    let icons: Vec<Pixmap> = item.get_property("IconPixmap").await.unwrap();
    let [(width, height, argb)] = icons.as_slice() else {
        panic!("one icon, got {}", icons.len());
    };
    assert_eq!(argb.len(), usize::try_from(width * height * 4).unwrap());
    let menu: OwnedObjectPath = item.get_property("Menu").await.unwrap();
    assert_eq!(menu.as_str(), MENU_PATH);
    assert_eq!(
        item.get_property::<String>("Status").await.unwrap(),
        "Active"
    );
    assert!(!item.get_property::<bool>("ItemIsMenu").await.unwrap());
    let (_, _, title, _): (String, Vec<Pixmap>, String, String) =
        item.get_property("ToolTip").await.unwrap();
    assert_eq!(title, "Bookclerk");
}

#[tokio::test]
async fn every_property_reads_in_one_call_with_the_specified_types() {
    let pair = connect(true).await;
    for (path, interface, expected) in [
        (
            ITEM_PATH,
            "org.kde.StatusNotifierItem",
            &[
                ("Category", "s"),
                ("Id", "s"),
                ("Title", "s"),
                ("Status", "s"),
                ("WindowId", "i"),
                ("IconThemePath", "s"),
                ("Menu", "o"),
                ("ItemIsMenu", "b"),
                ("IconName", "s"),
                ("IconPixmap", "a(iiay)"),
                ("OverlayIconName", "s"),
                ("OverlayIconPixmap", "a(iiay)"),
                ("AttentionIconName", "s"),
                ("AttentionIconPixmap", "a(iiay)"),
                ("AttentionMovieName", "s"),
                ("ToolTip", "(sa(iiay)ss)"),
            ][..],
        ),
        (
            MENU_PATH,
            "com.canonical.dbusmenu",
            &[
                ("Version", "u"),
                ("TextDirection", "s"),
                ("Status", "s"),
                ("IconThemePath", "as"),
            ][..],
        ),
    ] {
        let all: HashMap<String, OwnedVariant> =
            proxy(&pair.panel, path, "org.freedesktop.DBus.Properties")
                .await
                .call("GetAll", &(interface,))
                .await
                .unwrap();
        let found: HashMap<&str, String> = all
            .iter()
            .map(|(name, value)| (name.as_str(), value.value_signature().to_string()))
            .collect();
        let expected: HashMap<&str, String> = expected
            .iter()
            .map(|(name, signature)| (*name, (*signature).to_string()))
            .collect();
        assert_eq!(found, expected, "{interface}");
    }
}

#[tokio::test]
async fn the_panel_reads_the_whole_menu() {
    let pair = connect(true).await;
    let menu = pair.menu().await;
    let (_, root): (u32, ReadNode) = menu
        .call("GetLayout", &(0, -1, Vec::<String>::new()))
        .await
        .unwrap();
    assert_eq!(text(&root, "children-display").as_deref(), Some("submenu"));
    let children: Vec<ReadNode> = root
        .2
        .into_iter()
        .map(|child| child.try_into().unwrap())
        .collect();
    let lines: Vec<(i32, Option<String>, Option<String>)> = children
        .iter()
        .map(|child| (child.0, text(child, "label"), text(child, "type")))
        .collect();
    let label = |id, label: &str| (id, Some(label.to_string()), None);
    assert_eq!(
        lines,
        [
            label(1, "Open Bookclerk"),
            label(2, "Scan library"),
            label(3, "Copy sign-in link"),
            (4, None, Some("separator".to_string())),
            label(5, "Hide tray"),
        ]
    );
    // No levels below the parent when none are asked for.
    let (_, root): (u32, ReadNode) = menu
        .call("GetLayout", &(0, 0, Vec::<String>::new()))
        .await
        .unwrap();
    assert!(root.2.is_empty());
    assert!(menu
        .call::<_, _, (u32, ReadNode)>("GetLayout", &(9, -1, Vec::<String>::new()))
        .await
        .is_err());
}

#[tokio::test]
async fn the_panel_reads_chosen_properties() {
    let pair = connect(true).await;
    let menu = pair.menu().await;
    let found: Vec<(i32, HashMap<String, OwnedVariant>)> = menu
        .call("GetGroupProperties", &(vec![5, 9, 5], vec!["icon-name"]))
        .await
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].0, 5);
    assert_eq!(found[0].1.keys().collect::<Vec<_>>(), ["icon-name"]);
    let all: Vec<(i32, HashMap<String, OwnedVariant>)> = menu
        .call(
            "GetGroupProperties",
            &(Vec::<i32>::new(), Vec::<String>::new()),
        )
        .await
        .unwrap();
    assert_eq!(all.len(), 6);
    let label: OwnedVariant = menu.call("GetProperty", &(2, "label")).await.unwrap();
    assert_eq!(String::try_from(label).unwrap(), "Scan library");
    for (id, name) in [(2, "icon-name"), (9, "label")] {
        assert!(menu
            .call::<_, _, OwnedVariant>("GetProperty", &(id, name))
            .await
            .is_err());
    }
}

#[tokio::test]
async fn clicks_are_queued_in_order() {
    let pair = connect(true).await;
    let item = pair.item().await;
    let menu = pair.menu().await;
    let none = || Variant::from(0_i32);
    item.call::<_, _, ()>("Activate", &(3, 4)).await.unwrap();
    // Nothing happens for these.
    item.call::<_, _, ()>("SecondaryActivate", &(3, 4))
        .await
        .unwrap();
    item.call::<_, _, ()>("Scroll", &(1, "vertical"))
        .await
        .unwrap();
    item.call::<_, _, ()>("ProvideXdgActivationToken", &("token",))
        .await
        .unwrap();
    menu.call::<_, _, ()>("Event", &(2, "hovered", none(), 0_u32))
        .await
        .unwrap();
    menu.call::<_, _, ()>("Event", &(4, "clicked", none(), 0_u32))
        .await
        .unwrap();
    menu.call::<_, _, ()>("Event", &(0, "opened", none(), 0_u32))
        .await
        .unwrap();
    for id in [2, 3] {
        menu.call::<_, _, ()>("Event", &(id, "clicked", none(), 0_u32))
            .await
            .unwrap();
    }
    let missing: Vec<i32> = menu
        .call(
            "EventGroup",
            &(vec![
                (9, "clicked", none(), 0_u32),
                (5, "clicked", none(), 0_u32),
            ],),
        )
        .await
        .unwrap();
    assert_eq!(missing, [9]);
    assert_eq!(
        pair.clicks.try_iter().collect::<Vec<_>>(),
        [
            TrayAction::Open,
            TrayAction::Scan,
            TrayAction::CopySignInLink,
            TrayAction::Hide,
        ]
    );
}

#[tokio::test]
async fn ids_that_name_nothing_are_refused() {
    let pair = connect(true).await;
    let menu = pair.menu().await;
    let click = |id: i32| (id, "clicked", Variant::from(0_i32), 0_u32);
    assert!(menu.call::<_, _, ()>("Event", &click(9)).await.is_err());
    assert!(menu
        .call::<_, _, Vec<i32>>("EventGroup", &(vec![click(-1), click(6)],))
        .await
        .is_err());
    assert!(!menu.call::<_, _, bool>("AboutToShow", &(0,)).await.unwrap());
    assert!(menu.call::<_, _, bool>("AboutToShow", &(9,)).await.is_err());
    let (updated, missing): (Vec<i32>, Vec<i32>) = menu
        .call("AboutToShowGroup", &(vec![0, 1, 9],))
        .await
        .unwrap();
    assert!(updated.is_empty());
    assert_eq!(missing, [9]);
    assert!(pair
        .item()
        .await
        .call::<_, _, ()>("ContextMenu", &(0, 0))
        .await
        .is_err());
    assert_eq!(pair.clicks.try_iter().count(), 0);
}

#[tokio::test]
async fn the_item_registers_with_a_panel_that_shows_it() {
    for has_host in [true, false] {
        let pair = connect(has_host).await;
        let shown = register(&pair.tray, "org.kde.StatusNotifierItem-1-1")
            .await
            .unwrap();
        assert_eq!(shown, has_host);
        assert_eq!(
            *pair.registered.lock().unwrap(),
            ["org.kde.StatusNotifierItem-1-1"]
        );
    }
}

/// Waits until `done`, and fails with `what` when that takes too long.
async fn until(what: &str, done: impl Fn() -> bool) {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    while !done() {
        assert!(tokio::time::Instant::now() < deadline, "{what}");
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
}

/// Sends the signal that the watcher's name went from `old` to `new`.
async fn owner_changed(panel: &zbus::Connection, old: &str, new: &str) {
    let change = zbus::Message::signal(
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "NameOwnerChanged",
    )
    .sender("org.freedesktop.DBus")
    .build(&(WATCHER, old, new))
    .unwrap();
    panel.send(&change).await.unwrap();
}

/// Changes whether anything shows the watcher's items, and sends its
/// `signal` that says so.
async fn host_changed(panel: &zbus::Connection, has_host: bool, signal: &str) {
    panel
        .object_server()
        .interface::<_, FakeWatcher>("/StatusNotifierWatcher")
        .await
        .unwrap()
        .get_mut()
        .await
        .has_host = has_host;
    let change = zbus::Message::signal("/StatusNotifierWatcher", WATCHER, signal)
        .sender(PANEL)
        .build(&())
        .unwrap();
    panel.send(&change).await.unwrap();
}

/// The desktop app's tray at one end of a socket pair and a panel at the
/// other: an item with a check mark for `true` and a button for `false`.
async fn marked_item(
    has_host: bool,
) -> (
    PanelItem<bool>,
    zbus::Connection,
    Arc<Mutex<Vec<String>>>,
    Receiver<bool>,
) {
    let (ours, theirs) = UnixStream::pair().unwrap();
    let (actions, clicks) = mpsc::channel();
    let menu = menu::Menu::new(vec![
        Entry::Button {
            label: "Open",
            icon_name: "",
            action: false,
        },
        Entry::Check {
            label: "Marked",
            checked: false,
            action: true,
        },
    ]);
    let look = Look {
        id: "marked",
        icon: crate::icon::tray_icon(),
        description: "",
        activate: false,
    };
    let on_click = Arc::new(move |action| {
        let _ = actions.send(action);
    });
    let builder = Builder::unix_stream(ours).p2p();
    let (item, (panel, registered)) = tokio::join!(
        PanelItem::on(builder, look, menu, on_click),
        panel(theirs, has_host)
    );
    (item.unwrap(), panel, registered, clicks)
}

#[tokio::test]
async fn a_new_panel_gets_the_item_again() {
    let (item, panel, registered, _clicks) = marked_item(true).await;
    assert!(item.is_shown());
    owner_changed(&panel, ":1.1", "").await;
    until("still shown without a panel", || !item.is_shown()).await;
    owner_changed(&panel, "", ":1.2").await;
    until("never shown again", || item.is_shown()).await;
    assert_eq!(*registered.lock().unwrap(), [item_name(), item_name()]);
    item.remove().await.unwrap();
    // Nothing answers for the item any more.
    tokio::time::timeout(std::time::Duration::from_secs(20), panel.closed())
        .await
        .unwrap();
}

#[tokio::test]
async fn an_item_waits_for_something_to_show_it() {
    let (item, panel, registered, _clicks) = marked_item(false).await;
    assert!(!item.is_shown());
    // The part of the desktop that shows icons starts after the watcher.
    host_changed(&panel, true, "StatusNotifierHostRegistered").await;
    until("never shown", || item.is_shown()).await;
    host_changed(&panel, false, "StatusNotifierHostUnregistered").await;
    until("still shown", || !item.is_shown()).await;
    // The watcher kept the item all along.
    assert_eq!(*registered.lock().unwrap(), [item_name()]);
}

#[tokio::test]
async fn a_check_mark_changes_only_when_the_app_says_so() {
    let (item, panel, _registered, clicks) = marked_item(true).await;
    let menu = proxy(&panel, MENU_PATH, "com.canonical.dbusmenu").await;
    let state = || async {
        let state: OwnedVariant = menu
            .call("GetProperty", &(2, "toggle-state"))
            .await
            .unwrap();
        i32::try_from(state).unwrap()
    };
    let mut updates = menu.receive_signal("ItemsPropertiesUpdated").await.unwrap();
    menu.call::<_, _, ()>("Event", &(2, "clicked", Variant::from(0_i32), 0_u32))
        .await
        .unwrap();
    assert!(clicks.recv().unwrap());
    assert_eq!(state().await, 0);
    for on in [true, true, false] {
        item.set_checked(true, on).await.unwrap();
        let update = updates.next().await.unwrap();
        let (changed, removed): Updated = update.body().deserialize().unwrap();
        assert!(removed.is_empty());
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].0, 2);
        let told = i32::try_from(changed[0].1["toggle-state"].clone()).unwrap();
        assert_eq!(told, i32::from(on));
        assert_eq!(state().await, i32::from(on));
    }
    // A line without a mark has none to set.
    item.set_checked(false, true).await.unwrap();
    assert_eq!(state().await, 0);
}
