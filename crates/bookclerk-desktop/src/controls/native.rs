//! The media controls of Windows and macOS, through `souvlaki`.

use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
    SeekDirection,
};
use tauri::AppHandle;
#[cfg(windows)]
use tauri::Manager as _;
use tokio::runtime::Handle;

use super::{Button, Direction, NowPlaying, Playback, DISPLAY_NAME};

/// The system's media controls; made and used on the main thread only.
pub struct Controls(MediaControls);

impl Controls {
    /// Makes the controls for the main window of `app` and hands the
    /// buttons pressed there to `on_button`. Runs on the main thread.
    ///
    /// # Returns
    ///
    /// `None` when this system has none to offer; the player still plays.
    pub fn attach(
        app: &AppHandle,
        _runtime: &Handle,
        on_button: impl Fn(Button) + Send + Sync + 'static,
    ) -> Option<Self> {
        #[cfg(windows)]
        let hwnd = app
            .get_webview_window(bookclerkd::embedded::MAIN_WINDOW_LABEL)
            .and_then(|window| window.hwnd().ok())
            .map(|hwnd| hwnd.0);
        #[cfg(not(windows))]
        let hwnd = {
            // Only Windows ties the controls to a window.
            let _ = app;
            None
        };
        let config = PlatformConfig {
            display_name: DISPLAY_NAME,
            dbus_name: "",
            hwnd,
        };
        let attached = MediaControls::new(config).and_then(|mut controls| {
            controls.attach(move |event| {
                if let Some(button) = button(&event) {
                    on_button(button);
                }
            })?;
            Ok(controls)
        });
        match attached {
            Ok(controls) => Some(Self(controls)),
            Err(err) => {
                tracing::info!(error = ?err, "no system media controls");
                None
            }
        }
    }

    /// Shows what is playing.
    pub fn describe(&mut self, playing: &NowPlaying) {
        let metadata = MediaMetadata {
            title: playing.title.as_deref(),
            artist: playing.artist.as_deref(),
            duration: playing.duration,
            ..MediaMetadata::default()
        };
        if let Err(err) = self.0.set_metadata(metadata) {
            tracing::debug!(error = ?err, "media controls refused the metadata");
        }
    }

    /// Shows playing or paused, with the position.
    pub fn set_playback(&mut self, playback: Playback) {
        let playback = match playback {
            Playback::Stopped => MediaPlayback::Stopped,
            Playback::Paused(at) => MediaPlayback::Paused {
                progress: Some(MediaPosition(at)),
            },
            Playback::Playing(at) => MediaPlayback::Playing {
                progress: Some(MediaPosition(at)),
            },
        };
        if let Err(err) = self.0.set_playback(playback) {
            tracing::debug!(error = ?err, "media controls refused the state");
        }
    }
}

/// The button an event stands for, or `None` for one the player has no use
/// for.
fn button(event: &MediaControlEvent) -> Option<Button> {
    let direction = |direction: &SeekDirection| match direction {
        SeekDirection::Forward => Direction::Forward,
        SeekDirection::Backward => Direction::Backward,
    };
    Some(match event {
        MediaControlEvent::Play => Button::Play,
        MediaControlEvent::Pause => Button::Pause,
        MediaControlEvent::Toggle => Button::Toggle,
        MediaControlEvent::Stop => Button::Stop,
        MediaControlEvent::Next => Button::Next,
        MediaControlEvent::Previous => Button::Previous,
        MediaControlEvent::Seek(way) => Button::Seek(direction(way)),
        MediaControlEvent::SeekBy(way, by) => Button::SeekBy(direction(way), *by),
        MediaControlEvent::SetPosition(MediaPosition(at)) => Button::SetPosition(*at),
        MediaControlEvent::Raise => Button::Raise,
        _ => return None,
    })
}
