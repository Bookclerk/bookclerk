//! The system's media controls: MPRIS on Linux, the System Media Transport
//! Controls on Windows, Now Playing on macOS.
//!
//! [`Controls`] shows what plays and hands the buttons pressed there to a
//! handler. Linux serves MPRIS through `mpris-server`; Windows and macOS go
//! through `souvlaki`. Both have the same methods, so the player
//! ([`crate::player`]) does not know which it drives.

use std::time::Duration;

#[cfg(all(unix, not(target_os = "macos")))]
mod mpris;
#[cfg(not(all(unix, not(target_os = "macos"))))]
mod native;

#[cfg(all(unix, not(target_os = "macos")))]
pub use mpris::Controls;
#[cfg(not(all(unix, not(target_os = "macos"))))]
pub use native::Controls;

/// The name the controls show.
const DISPLAY_NAME: &str = "Bookclerk";

/// What the controls describe as playing. The default describes nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NowPlaying {
    /// Book title.
    pub title: Option<String>,
    /// Authors.
    pub artist: Option<String>,
    /// The edition's length, once known.
    pub duration: Option<Duration>,
}

/// Whether the controls show playing, and where.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Playback {
    /// Nothing is loaded.
    #[default]
    Stopped,
    /// Paused at a position from the edition's start.
    Paused(Duration),
    /// Playing from a position from the edition's start.
    Playing(Duration),
}

/// Which way a seek goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// Towards the end.
    Forward,
    /// Towards the start.
    Backward,
}

/// A button pressed in the controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    all(unix, not(target_os = "macos")),
    allow(dead_code, reason = "MPRIS has no seek without an amount")
)]
pub enum Button {
    /// Play.
    Play,
    /// Pause.
    Pause,
    /// Play when paused, pause when playing.
    Toggle,
    /// Stop.
    Stop,
    /// The next track.
    Next,
    /// The previous track.
    Previous,
    /// Seek by the listener's usual step.
    Seek(Direction),
    /// Seek by an amount.
    SeekBy(Direction, Duration),
    /// Go to a position from the edition's start.
    SetPosition(Duration),
    /// Bring the window to the front.
    Raise,
}
