//! Tests of `bookclerk_library::store::store_personal`, moved out of the
//! library's unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::store_personal::*;

/// The parent module's tests, moved out of the library crate.
#[path = "store_personal_tests.rs"]
pub mod tests;

use super::personal_merge::{
    CopyTimelineCut, LocalPersonal, Observed, PersonalBaseline, PersonalPull, PulledTimes, Ratings,
    Review,
};
use super::playback::{reaches_end, PlaybackMs, PlaybackProgressEdit};
use super::user_title_state::{FieldEdit, UserStateEdit};
use super::{now_str, parse_dt, LibraryStore};
use crate::entities::{
    playback_progress, store_personal_baseline, store_personal_sync, user_reviews, user_title_state,
};
use crate::error::{LibraryError, Result};
