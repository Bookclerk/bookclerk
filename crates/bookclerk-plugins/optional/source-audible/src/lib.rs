//! Audible storefront guest: OAuth login, library scan, catalog lookups and
//! download + decrypt, over [audible-rs](https://github.com/mkb79/audible-rs).
//!
//! The binary serves these to the host as a jailed plugin guest. The host
//! seals the credentials and passes them in on each call; nothing here opens
//! the library database.

// Pre-existing sites, grandfathered until fixed: https://github.com/Bookclerk/bookclerk/issues/284
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::expect_used,
    clippy::unwrap_used
)]

mod artifacts;
mod auth;
pub mod catalog;
mod cdm;
mod download;
mod drm;
mod error;
mod guest;
mod options;
mod personal;
pub mod quality;
mod retry;
mod sync;
mod throttle;
mod widevine;
mod wishlist;

/// Plugin id of this storefront (`audible`), stamped on accounts it returns.
pub const ID: &str = "audible";

pub use artifacts::fetch_chapter_info;
/// What the sign-in reads from the browser's form and from Amazon's pages,
/// public so the `audible_sign_in` fuzz target and its replay test drive
/// the code the sign-in runs.
pub use audible_rs::auth::{
    device::DeviceKind,
    login::{CredentialForm, Credentials, LoginDefaults, SignedIn, SubmittedLogin},
};
/// The Widevine device check, public so the `widevine_device` fuzz target
/// and its replay test drive the code a fetch runs.
pub use cdm::{
    check_wvd, DeviceService, OwnDevice, ServiceAddress, DEVICE_SERVICE_PERMISSION, MAX_WVD_BYTES,
    OWN_DEVICE_SETTING,
};
pub use download::{request_content_license, summarize_license, LicenseSummary};
/// The progressive decrypt passes, public so the `audible_decrypt` fuzz
/// target and its replay test drive the code a fetch runs.
pub use drm::{decrypt_adrm_native, decrypt_cenc_native, DecryptOutcome, DrmError};
pub use error::{AudibleError, Result};
pub use guest::{
    deregister_device, guest_fetch_title, guest_login_complete, guest_login_request,
    guest_login_start, guest_quality_offers, guest_refresh_credentials, guest_revoke_account,
    guest_scan_page, AudibleScanCursor,
};
pub use options::{Bitrate, DownloadOptions};
pub use personal::{
    guest_read_personal_state, guest_write_personal_state, rating_scale, reads as personal_reads,
    writes as personal_writes,
};
pub use sync::{
    collect_account_books, fetch_library_page, item_to_scan_book, LibraryPageRequest,
    LibraryPageRows,
};
pub use wishlist::guest_list_wanted_titles;
