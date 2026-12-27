//! The Tauri window and the `bookclerk` custom scheme that feeds it.

use std::future::Future;
use std::sync::{Arc, Mutex};

use bookclerk_window_policy::browser_url;
use bookclerkd::embedded::{
    live_refusal, restart_is_requested, restart_requested, EmbeddedHost, EmbeddedOptions,
    LiveRefusal, Navigation, MAIN_WINDOW_LABEL,
};
use tauri::ipc::Channel;
use tauri::webview::PageLoadEvent;
use tauri::{
    AppHandle, Manager as _, RunEvent, State, Url, Webview, WebviewUrl, WebviewWindowBuilder,
    WindowEvent,
};
use tauri_plugin_dialog::{DialogExt as _, FilePath};
use tokio::runtime::{Handle, Runtime};
use tokio::task::AbortHandle;

use crate::alert::Alert;
use crate::background::{
    ask_on_close, hide_window, keep_in_step, show_window, starts_in_background, window_wanted,
    Background, OnClose, WindowWanted,
};
#[cfg(not(any(windows, target_os = "macos")))]
use crate::instance::{Instance, Start};
use crate::login::{LoginStart, BACKGROUND_ARG};
use crate::player::{NativePlayer, PlayerCommand};

/// The custom scheme the web app is served on.
const SCHEME: &str = "bookclerk";

/// The name the OS log facility records for this process.
const LOG_IDENTIFIER: &str = "bookclerk-desktop";

/// The app's origin. WebView2 (Windows) only loads custom schemes as
/// `http://<scheme>.localhost`; the other webviews take `<scheme>://`.
#[cfg(windows)]
const APP_ORIGIN: &str = "http://bookclerk.localhost";
/// The app's origin. WebView2 (Windows) only loads custom schemes as
/// `http://<scheme>.localhost`; the other webviews take `<scheme>://`.
#[cfg(not(windows))]
const APP_ORIGIN: &str = "bookclerk://localhost";

/// What the `live` command needs: the host, the runtime its feed runs on,
/// and the feed running now, which the next call replaces.
struct LiveFeed {
    /// The in-process host whose live frames are fed.
    host: Arc<EmbeddedHost>,
    /// The runtime the host runs on.
    runtime: Handle,
    /// The feed for the page that called last; a page that reloads or
    /// reconnects calls again, and the old feed stops.
    current: Mutex<Option<AbortHandle>>,
}

/// The page's live updates: starts feeding `on_frame` the frames the
/// `/api/live` socket would carry (see [`EmbeddedHost::live`]), replacing
/// any feed an earlier call started.
///
/// Allowed by the window's capability (`capabilities/main.json`), and only
/// on the app's own pages: the library's sign-in pages the window shows
/// during a join or a library card sign-in are remote, so Tauri refuses
/// them. The page passes nothing but the channel.
///
/// # Arguments
///
/// * `webview` - The calling webview; anything but the main window on
///   one of the app's own pages is refused (see [`live_refusal`]).
/// * `feed` - The host and the current feed.
/// * `on_frame` - The page's channel; each frame is its JSON text.
///
/// # Errors
///
/// Returns an error when another webview, or a page that is not the app's
/// own, calls it.
#[tauri::command]
fn live(
    webview: Webview,
    feed: State<'_, LiveFeed>,
    on_frame: Channel<String>,
) -> Result<(), String> {
    own_page(&webview)?;
    let host = Arc::clone(&feed.host);
    let task = feed.runtime.spawn(async move {
        host.live(move |text| on_frame.send(text).is_ok()).await;
    });
    let previous = match feed.current.lock() {
        Ok(mut current) => current.replace(task.abort_handle()),
        Err(poisoned) => poisoned.into_inner().replace(task.abort_handle()),
    };
    let replaced = previous.is_some();
    if let Some(previous) = previous {
        previous.abort();
    }
    tracing::debug!(replaced, "window live updates started");
    Ok(())
}

/// Refuses any caller but the main window on one of the app's own pages
/// (see [`live_refusal`]).
///
/// # Errors
///
/// Says which rule the caller broke.
fn own_page(webview: &Webview) -> Result<(), String> {
    let page = webview.url().map(String::from).unwrap_or_default();
    match live_refusal(webview.label(), &page) {
        None => Ok(()),
        Some(LiveRefusal::OtherWebview) => Err("this is for the main window".into()),
        Some(LiveRefusal::ForeignPage) => Err("this is for the app's own pages".into()),
    }
}

/// One command to the window's own player (see [`crate::player`]): load,
/// play, pause, seek, speed, stop, probe, or what the system's media
/// controls show.
///
/// # Arguments
///
/// * `webview` - The calling webview; refused unless it is the main window
///   on one of the app's own pages.
/// * `player` - The window's player.
/// * `command` - The command, as the page's JSON object.
///
/// # Returns
///
/// For `probe`, the track's length in milliseconds when known.
///
/// # Errors
///
/// Returns an error for a foreign caller, a command out of range, or one
/// that could not run (no audio device, a track the host refused).
#[tauri::command]
async fn player(
    webview: Webview,
    player: State<'_, NativePlayer>,
    command: PlayerCommand,
) -> Result<Option<u64>, String> {
    own_page(&webview)?;
    player.run(command).await
}

/// Sends the window's player's events to `on_event` from now on, replacing
/// the channel an earlier call gave.
///
/// # Errors
///
/// Returns an error for a foreign caller.
#[tauri::command]
fn player_events(
    webview: Webview,
    player: State<'_, NativePlayer>,
    on_event: Channel<String>,
) -> Result<(), String> {
    own_page(&webview)?;
    player.subscribe(on_event);
    Ok(())
}

/// Posts one system notification for an inbox entry (see [`crate::alert`]).
///
/// # Arguments
///
/// * `webview` - The calling webview; refused unless it is the main window
///   on one of the app's own pages.
/// * `title` - The entry's title.
/// * `body` - The entry's plain-text body.
///
/// # Errors
///
/// Returns an error for a foreign caller, an empty title, or a system that
/// did not show it.
#[tauri::command]
async fn notify(webview: Webview, title: String, body: String) -> Result<(), String> {
    own_page(&webview)?;
    let alert = Alert::new(&title, &body)?;
    // The notification server answers over D-Bus (or the platform's own
    // service); keep that wait off the main thread.
    let app_id = webview.config().identifier.clone();
    tauri::async_runtime::spawn_blocking(move || alert.show(&app_id))
        .await
        .map_err(|err| format!("the notification did not run: {err}"))?
}

/// Opens a page in the system's default browser: the store sign-in a clerk
/// starts on its library, and the library's own pages.
///
/// The browser is another program, so only web addresses pass
/// ([`bookclerk_window_policy::browser_url`]). The system may start it with
/// the address on a command line; a sign-in's address works once, so it is
/// worth nothing by the time anyone could read it there.
///
/// # Arguments
///
/// * `webview` - The calling webview; refused unless it is the main window
///   on one of the app's own pages.
/// * `url` - The page's absolute address.
///
/// # Errors
///
/// Returns an error for a foreign caller, an address that is not a web
/// page's, or a system without a browser.
#[tauri::command]
async fn open_in_browser(webview: Webview, url: String) -> Result<(), String> {
    own_page(&webview)?;
    let Some(url) = browser_url(&url) else {
        return Err("that is not an address the browser can open".into());
    };
    // Finding the browser can wait on the desktop's own services.
    tauri::async_runtime::spawn_blocking(move || open::that_detached(url))
        .await
        .map_err(|err| format!("the browser did not start: {err}"))?
        .map_err(|_| "no browser could be opened on this computer".to_owned())
}

/// What the consent form asks the system's picker for.
#[derive(Clone, Copy, Debug, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum HostPathKind {
    /// One file, such as a credentials file.
    File,
    /// One folder.
    Folder,
}

/// Opens the system's own file or folder picker so the operator can point a
/// plugin's requested host file somewhere else on this computer (the
/// consent form's "Read from" field). The page gets the chosen absolute
/// path, or nothing when the operator cancels; the host still checks it
/// against the protected folders when the grant is approved and on every
/// read, and the plugin never sees it.
///
/// Only the window offers this, because only here does the host run on the
/// same computer as the person choosing.
///
/// # Arguments
///
/// * `webview` - The calling webview; refused unless it is the main window
///   on one of the app's own pages.
/// * `kind` - Whether to pick a file or a folder.
///
/// # Returns
///
/// The chosen path, or `None` when the picker was closed without a choice.
///
/// # Errors
///
/// Returns an error for a foreign caller, or when the choice is not a path
/// on this computer or not valid UTF-8.
#[tauri::command]
async fn pick_host_path(webview: Webview, kind: HostPathKind) -> Result<Option<String>, String> {
    own_page(&webview)?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let dialog = webview
        .dialog()
        .file()
        .set_parent(&webview.window())
        .set_title(match kind {
            HostPathKind::File => "Choose the file to read",
            HostPathKind::Folder => "Choose the folder to read",
        });
    let done = move |chosen: Option<FilePath>| {
        // The page may have gone; then nobody waits for the answer.
        let _ = tx.send(chosen);
    };
    // The callback forms run the picker on the main thread and answer here,
    // so this command never blocks the UI or a runtime worker.
    match kind {
        HostPathKind::File => dialog.pick_file(done),
        HostPathKind::Folder => dialog.pick_folder(done),
    }
    let Some(chosen) = rx
        .await
        .map_err(|_| "the picker closed without answering")?
    else {
        return Ok(None);
    };
    let path = chosen
        .into_path()
        .map_err(|err| format!("the choice is not a path on this computer: {err}"))?;
    path.into_os_string()
        .into_string()
        .map(Some)
        .map_err(|_| "the chosen path is not valid UTF-8".into())
}

/// The environment variables that point a run at other files or another
/// configuration than the installed app's.
const ELSEWHERE: [&str; 2] = ["BOOKCLERK_FILES_DIR", "BOOKCLERK_CONFIG"];

/// Starts the host, opens the window and runs until the app ends: when the
/// window closes, or for a branch when the person quits from the tray.
///
/// With `--background` the window stays hidden. Another start on the same
/// files hands over to the app already running and exits.
///
/// # Errors
///
/// Returns an error when the Tokio runtime cannot be built, the host does
/// not start (see [`EmbeddedHost::start`]), or Tauri cannot build the app.
pub fn run() -> anyhow::Result<()> {
    let in_background =
        starts_in_background(std::env::args_os().map(|arg| arg.to_string_lossy().into_owned()));
    // The host's jobs run on these workers; give them the daemon's stack,
    // which an unoptimized build's acquire job needs.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("bookclerk-host")
        .thread_stack_size(bookclerkd::DAEMON_STACK_BYTES)
        .build()?;
    let own_files = ELSEWHERE
        .iter()
        .all(|name| std::env::var_os(name).is_none());

    let spawner = runtime.handle().clone();
    let builder = tauri::Builder::default().manage(WindowWanted::default());
    #[cfg(any(windows, target_os = "macos"))]
    let builder = if own_files {
        // First of the plugins, so a second start ends in `build`, before
        // it opens the files the running app has open.
        builder.plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if !starts_in_background(args) {
                show_window(app);
            }
        }))
    } else {
        builder
    };
    let app = builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(
            // Called from Rust only: no capability lets the page call it.
            tauri_plugin_autostart::Builder::new()
                .arg(BACKGROUND_ARG)
                .build(),
        )
        .invoke_handler(tauri::generate_handler![
            live,
            notify,
            open_in_browser,
            pick_host_path,
            player,
            player_events
        ])
        .register_asynchronous_uri_scheme_protocol(SCHEME, move |ctx, request, responder| {
            let host = Arc::clone(&ctx.app_handle().state::<Arc<EmbeddedHost>>());
            spawner.spawn(async move {
                responder.respond(host.handle(request).await);
            });
        })
        .setup(move |app| Ok(open_window(app.handle(), !in_background)?))
        .build(tauri::generate_context!())?;
    #[cfg(not(any(windows, target_os = "macos")))]
    if own_files {
        // Before the host opens the files the running app has open.
        let handle = app.handle().clone();
        let claim = crate::instance::claim(in_background, move || show_window(&handle));
        match on_worker(&runtime, claim)? {
            Start::First(Some(instance)) => {
                app.manage(instance);
            }
            Start::First(None) => {}
            Start::Again => return Ok(()),
        }
    }

    // The window opens in `setup`, once `run` starts the event loop, so
    // everything it needs is managed by then.
    let host = Arc::new(on_worker(
        &runtime,
        EmbeddedHost::start(EmbeddedOptions::default(), LOG_IDENTIFIER),
    )?);
    app.manage(Arc::clone(&host));
    app.manage(LiveFeed {
        host: Arc::clone(&host),
        runtime: runtime.handle().clone(),
        current: Mutex::new(None),
    });
    app.manage(NativePlayer::new(
        Arc::clone(&host),
        runtime.handle().clone(),
        app.handle().clone(),
    ));
    // A development build's path is no program to start with the computer.
    let login = if own_files && !cfg!(debug_assertions) {
        let host = Arc::clone(&host);
        let files_dir = on_worker(&runtime, async move { host.files_dir().await });
        Some(LoginStart::new(&files_dir))
    } else {
        None
    };
    // The Dock brings back a hidden window on macOS, whatever its files.
    #[cfg(any(windows, target_os = "macos"))]
    let reopens = own_files || cfg!(target_os = "macos");
    // Only the name on the session bus lets a later start reach this one.
    #[cfg(not(any(windows, target_os = "macos")))]
    let reopens = app.try_state::<Instance>().is_some();
    app.manage(Background::new(host.branch(), login, reopens));
    {
        let _runtime = runtime.enter();
        bookclerk_config::task::spawn_service(
            "desktop.background",
            keep_in_step(app.handle().clone(), in_background),
        );
        #[cfg(unix)]
        bookclerk_config::task::spawn_service(
            "desktop.signals",
            end_when_told(app.handle().clone()),
        );
        bookclerk_config::task::spawn_service(
            "desktop.restart",
            end_for_restart(app.handle().clone()),
        );
    }

    app.run(move |app, event| match event {
        RunEvent::WindowEvent {
            event: WindowEvent::CloseRequested { api, .. },
            ..
        } => match app.state::<Background>().on_close() {
            OnClose::Quit => {}
            OnClose::Hide => {
                api.prevent_close();
                hide_window(app);
            }
            OnClose::Ask => {
                api.prevent_close();
                ask_on_close(app);
            }
        },
        // The Dock icon of an app whose window is hidden.
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => show_window(app),
        // A `bookclerk://` link was followed. macOS starts the app or hands
        // the link to the running one; elsewhere it starts the app again,
        // which shows the one already running. The link says nothing else:
        // any page can open one, so its text is never read.
        #[cfg(target_os = "macos")]
        RunEvent::Opened { .. } => show_window(app),
        RunEvent::Exit => {
            let host = Arc::clone(&host);
            on_worker(&runtime, async move { host.shutdown().await });
            if restart_is_requested() {
                // The new process must not take this one for the running app.
                #[cfg(any(windows, target_os = "macos"))]
                tauri_plugin_single_instance::destroy(app);
                #[cfg(not(any(windows, target_os = "macos")))]
                if app.try_state::<Instance>().is_some() {
                    let app = app.clone();
                    on_worker(&runtime, async move {
                        app.state::<Instance>().release().await;
                    });
                }
                start_again(app);
            }
        }
        _ => {}
    });
    Ok(())
}

/// Opens the app's window.
///
/// # Arguments
///
/// * `app` - The running app, which manages the host.
/// * `visible` - Whether to show it; a hidden one loads the page all the
///   same, whose inbox alerts then work from the tray.
///
/// # Errors
///
/// Returns an error when the window cannot be built.
fn open_window(app: &AppHandle, visible: bool) -> anyhow::Result<()> {
    let start = Url::parse(&format!("{APP_ORIGIN}/"))?;
    let host = Arc::clone(&app.state::<Arc<EmbeddedHost>>());
    let shows = Arc::clone(&host);
    let handle = app.clone();
    WebviewWindowBuilder::new(app, MAIN_WINDOW_LABEL, WebviewUrl::CustomProtocol(start))
        .title("Bookclerk")
        .inner_size(1280.0, 820.0)
        .min_inner_size(480.0, 360.0)
        .visible(visible)
        .on_navigation(move |url| match host.navigation(url.as_str()) {
            Navigation::App | Navigation::SignIn => true,
            Navigation::SignInReturn(path_and_query) => {
                return_to_app(&handle, &path_and_query);
                false
            }
            Navigation::Refuse => {
                tracing::info!(url = %url, "window refused to navigate away from the app");
                false
            }
        })
        // Called with `Started` once the new page has replaced the last one
        // and before it runs, on every platform's webview.
        .on_page_load(move |_, load| {
            if load.event() == PageLoadEvent::Started {
                shows.page_shown(load.url().as_str());
            }
        })
        .build()?;
    if window_wanted(app) {
        // Opened again while this start in the background was loading.
        show_window(app);
    }
    Ok(())
}

/// Ends the app when the system tells it to stop (`SIGTERM`, as at the end
/// of the person's session, or `SIGINT`), so its host shuts down cleanly.
#[cfg(unix)]
async fn end_when_told(app: AppHandle) {
    use tokio::signal::unix::{signal, SignalKind};
    let (mut terminate, mut interrupt) = match (
        signal(SignalKind::terminate()),
        signal(SignalKind::interrupt()),
    ) {
        (Ok(terminate), Ok(interrupt)) => (terminate, interrupt),
        (Err(err), _) | (_, Err(err)) => {
            tracing::warn!(error = %err, "could not listen for the system's stop signals");
            return;
        }
    };
    tokio::select! {
        _ = terminate.recv() => {}
        _ = interrupt.recv() => {}
    }
    tracing::info!("told to stop");
    app.exit(0);
}

/// Ends the app once the host asks to start again on new bootstrap files
/// (it joined a library as a shared branch); [`start_again`] follows.
async fn end_for_restart(app: AppHandle) {
    restart_requested().await;
    app.exit(0);
}

/// Starts this app again as its host stops, with its window in view: the
/// person was just using it to join a library.
fn start_again(app: &AppHandle) {
    let started = tauri::process::current_binary(&app.env()).and_then(|binary| {
        let mut command = std::process::Command::new(binary);
        bookclerk_config::hand_secrets_to_restart(&mut command);
        command.spawn()
    });
    match started {
        Ok(_) => tracing::info!("starting again on the library's files"),
        Err(err) => tracing::error!(error = %err, "could not start again; open the app again"),
    }
}

/// Runs `work` on one of `runtime`'s worker threads, in the caller's span,
/// and waits for it.
///
/// The window owns the process main thread, which has 1 MiB of stack on
/// Windows. An unoptimized build's host start-up needs about 900 KiB of
/// poll frames ([`bookclerkd::DAEMON_STACK_BYTES`]), so the host's own work
/// is polled on the workers, never by `block_on` on this thread.
///
/// # Arguments
///
/// * `runtime` - The host's runtime, built with the daemon's stack size.
/// * `work` - The work to run.
///
/// # Returns
///
/// What `work` returned.
///
/// # Panics
///
/// Resumes a panic raised by `work`.
fn on_worker<T: Send + 'static>(
    runtime: &Runtime,
    work: impl Future<Output = T> + Send + 'static,
) -> T {
    let task = bookclerk_config::task::spawn_on(runtime.handle(), work);
    match runtime.block_on(task) {
        Ok(value) => value,
        // Nothing aborts the task, so the only error is its panic.
        Err(err) => std::panic::resume_unwind(err.into_panic()),
    }
}

/// Opens `path_and_query` on the app scheme: where the library's return
/// from a join or library card sign-in lands, so the app finishes it.
///
/// # Arguments
///
/// * `handle` - The running app.
/// * `path_and_query` - The return path and its query (code and state).
fn return_to_app(handle: &tauri::AppHandle, path_and_query: &str) {
    let target = match Url::parse(&format!("{APP_ORIGIN}{path_and_query}")) {
        Ok(target) => target,
        Err(err) => {
            tracing::warn!(error = %err, "sign-in return address is not a valid app URL");
            return;
        }
    };
    let window_handle = handle.clone();
    // Navigating from inside the navigation callback would re-enter the
    // webview; do it on the next turn of the main loop instead.
    let queued = handle.run_on_main_thread(move || {
        if let Some(window) = window_handle.get_webview_window(MAIN_WINDOW_LABEL) {
            if let Err(err) = window.navigate(target) {
                tracing::warn!(error = %err, "could not return the window to the app");
            }
        }
    });
    if let Err(err) = queued {
        tracing::warn!(error = %err, "could not queue the window's return to the app");
    }
}

#[cfg(test)]
mod tests {
    use super::on_worker;

    /// Recurses `depth` times with a 64 KiB frame each.
    #[inline(never)]
    fn burn(depth: usize) -> usize {
        let frame = std::hint::black_box([1u8; 64 * 1024]);
        if depth == 0 {
            return usize::from(frame[0]);
        }
        burn(depth - 1) + usize::from(std::hint::black_box(&frame)[depth])
    }

    #[test]
    fn host_work_gets_the_daemon_stack_whatever_thread_waits() {
        let depth = 48; // 3 MiB: three times a Windows main thread.
        let burned = std::thread::Builder::new()
            .stack_size(1024 * 1024)
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_multi_thread()
                    .thread_stack_size(bookclerkd::DAEMON_STACK_BYTES)
                    .build()
                    .unwrap();
                on_worker(&runtime, async move { burn(depth) })
            })
            .unwrap()
            .join()
            .unwrap();
        assert_eq!(burned, depth + 1);
    }

    #[test]
    #[should_panic(expected = "start failed")]
    fn a_panic_on_the_worker_reaches_the_caller() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        on_worker(&runtime, async { panic!("start failed") });
    }
}
