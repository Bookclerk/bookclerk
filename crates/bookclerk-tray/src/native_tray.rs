//! Windows / macOS tray via `tray-icon` + `winit` (default features off — no GTK).

use std::sync::Arc;

use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use winit::application::ApplicationHandler;
use winit::event::StartCause;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::WindowId;

use crate::client::{SharedTrayConfig, TrayConfig};
use crate::icon;

/// Events forwarded from the tray icon and menu into the winit loop.
#[derive(Debug)]
enum UserEvent {
    /// Tray icon interaction (click, move, leave).
    Tray(TrayIconEvent),
    /// Context-menu item activation.
    Menu(MenuEvent),
}

/// Owns the shared tray configuration and runs the native event loop.
pub struct BookclerkTray {
    /// The daemon and its address, for tray actions.
    config: SharedTrayConfig,
}

impl BookclerkTray {
    /// Creates a tray runner bound to `config`.
    pub fn new(config: SharedTrayConfig) -> Self {
        Self { config }
    }

    /// Builds the tray icon and blocks on the platform event loop.
    ///
    /// # Errors
    ///
    /// Returns an error when the event loop or tray icon cannot be created.
    pub fn run(self) -> anyhow::Result<()> {
        let event_loop = EventLoop::<UserEvent>::with_user_event().build()?;
        let proxy = event_loop.create_proxy();
        TrayIconEvent::set_event_handler(Some({
            let proxy = proxy.clone();
            move |event| {
                let _ = proxy.send_event(UserEvent::Tray(event));
            }
        }));
        // muda 0.22 keeps one replaceable handler per process, taken as an
        // `Arc`; the previous handler it returns is always `None` here.
        let _ = MenuEvent::set_event_handler(Some(Arc::new({
            let proxy = proxy.clone();
            move |event| {
                let _ = proxy.send_event(UserEvent::Menu(event));
            }
        })));

        let mut app = App {
            client: self.config,
            tray_icon: None,
            open_id: None,
            scan_id: None,
            token_id: None,
            quit_id: None,
        };
        event_loop.run_app(&mut app)?;
        Ok(())
    }
}

/// Winit application state for the Bookclerk tray icon and menu.
struct App {
    /// Shared config used by menu actions.
    client: SharedTrayConfig,
    /// Live tray icon handle, if creation succeeded.
    tray_icon: Option<TrayIcon>,
    /// Menu id for "Open Bookclerk".
    open_id: Option<tray_icon::menu::MenuId>,
    /// Menu id for "Scan library".
    scan_id: Option<tray_icon::menu::MenuId>,
    /// Menu id for "Copy sign-in link".
    token_id: Option<tray_icon::menu::MenuId>,
    /// Menu id for "Hide tray".
    quit_id: Option<tray_icon::menu::MenuId>,
}

impl App {
    /// Creates the tray icon and menu on first event-loop init.
    ///
    /// # Errors
    ///
    /// Returns an error when the menu or tray icon cannot be built.
    fn ensure_tray(&mut self) -> anyhow::Result<()> {
        if self.tray_icon.is_some() {
            return Ok(());
        }

        let open_i = MenuItem::new("Open Bookclerk", true, None);
        let scan_i = MenuItem::new("Scan library", true, None);
        let token_i = MenuItem::new("Copy sign-in link", true, None);
        let quit_i = MenuItem::new("Hide tray", true, None);

        let menu = Menu::new();
        menu.append(&open_i)?;
        menu.append(&scan_i)?;
        menu.append(&token_i)?;
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&quit_i)?;

        self.open_id = Some(open_i.id().clone());
        self.scan_id = Some(scan_i.id().clone());
        self.token_id = Some(token_i.id().clone());
        self.quit_id = Some(quit_i.id().clone());

        let icon = icon::tray_icon_rgba()?;
        self.tray_icon = Some(
            TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_tooltip("Bookclerk")
                .with_icon(icon)
                .build()?,
        );

        #[cfg(target_os = "macos")]
        if let Some(rl) = objc2_core_foundation::CFRunLoop::main() {
            rl.wake_up();
        }

        Ok(())
    }

    /// Runs `f` with a copy of the tray config, so the daemon can move the
    /// tray while an action runs. Logs poison errors.
    fn with_client(&self, f: impl FnOnce(&TrayConfig)) {
        let client = match self.client.lock() {
            Ok(guard) => guard.clone(),
            Err(err) => {
                tracing::error!(%err, "tray config lock poisoned");
                return;
            }
        };
        f(&client);
    }

    /// Opens the Bookclerk UI in the default browser.
    fn open_ui(&self) {
        self.with_client(|cfg| {
            if let Err(err) = cfg.open_ui() {
                tracing::warn!(%err, "open UI failed");
            }
        });
    }

    /// Starts a library scan.
    fn scan(&self) {
        self.with_client(|cfg| {
            if let Err(err) = cfg.trigger_scan() {
                tracing::warn!(%err, "scan failed");
            }
        });
    }

    /// Copies a loopback sign-in link to the system clipboard.
    fn copy_token(&self) {
        self.with_client(TrayConfig::copy_sign_in_link);
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn new_events(&mut self, _event_loop: &ActiveEventLoop, cause: StartCause) {
        if cause == StartCause::Init {
            if let Err(err) = self.ensure_tray() {
                tracing::error!(%err, "failed to create tray icon");
            }
        }
    }

    fn resumed(&mut self, _event_loop: &ActiveEventLoop) {}

    fn window_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        _event: winit::event::WindowEvent,
    ) {
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Tray(TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }) => self.open_ui(),
            UserEvent::Tray(_) => {}
            UserEvent::Menu(event) => {
                if Some(&event.id) == self.open_id.as_ref() {
                    self.open_ui();
                } else if Some(&event.id) == self.scan_id.as_ref() {
                    self.scan();
                } else if Some(&event.id) == self.token_id.as_ref() {
                    self.copy_token();
                } else if Some(&event.id) == self.quit_id.as_ref() {
                    self.tray_icon.take();
                    event_loop.exit();
                }
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        event_loop.set_control_flow(ControlFlow::Wait);
    }
}
