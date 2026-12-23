//! Which requests to the desktop's media controls reach the player.
//!
//! On Linux any program on the session bus can ask the window's MPRIS
//! object to seek or to go to a position. These functions decide what such
//! a request asks for, from the plain numbers and text it carries, so the
//! `media_controls` fuzz target drives the same code the window does.

use std::time::Duration;

/// The id of whatever is loaded. The page plays one edition at a time, on
/// one timeline, so there is only ever one track.
pub const TRACK: &str = "/app/bookclerk/track";

/// A seek from where the player is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seek {
    /// Towards the end, by this much.
    Forward(Duration),
    /// Towards the start, by this much.
    Backward(Duration),
}

/// What is loaded in the player.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Loaded {
    /// The edition's length, once known.
    pub length: Option<Duration>,
}

/// What a request to seek by `offset` microseconds asks for. A negative
/// offset seeks towards the start.
pub fn seek(offset: i64) -> Seek {
    let by = Duration::from_micros(offset.unsigned_abs());
    if offset.is_negative() {
        Seek::Backward(by)
    } else {
        Seek::Forward(by)
    }
}

/// What a request to go to `position` microseconds into `track` asks for.
///
/// # Returns
///
/// The position to go to. `None` ignores the request, as the MPRIS
/// specification asks for one that names another track or lies outside this
/// one, and when nothing is loaded.
pub fn set_position(loaded: Option<Loaded>, track: &str, position: i64) -> Option<Duration> {
    let loaded = loaded?;
    let at = Duration::from_micros(u64::try_from(position).ok()?);
    let inside = loaded.length.is_none_or(|length| at <= length);
    (track == TRACK && inside).then_some(at)
}
