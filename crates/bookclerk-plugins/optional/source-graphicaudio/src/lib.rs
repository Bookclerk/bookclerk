//! GraphicAudio content source: auth, library sync, and DRM-free download.
//!
//! Access paths (see `docs/contributing/research/source-candidates.md`), selected by
//! the `access` plugin setting (default `web`):
//! 1. Browser Player (`/library`) — Magento session + CloudFront cookies
//! 2. Magento ZIP (`My Downloadable Products`) — opt-in (`access = "zip"`)
//! 3. Access App Retrofit API (`/access`) — opt-in device activation (`access = "device"`)

// Pre-existing sites, grandfathered until fixed: https://github.com/Bookclerk/bookclerk/issues/284
#![allow(clippy::cast_possible_truncation)]

mod auth;
mod catalog;
mod client;
mod detail;
mod download;
mod error;
pub mod guest;
mod http_util;
mod magento;
mod options;
mod source;
mod sync;

pub use auth::GraphicAudioAuthFile;
pub use catalog::{
    catalog_http_client, expand_from_product_id, expand_from_search, fetch_product_by_id,
    fetch_series_page, parse_catalog_grid, parse_related_products, search_catalog,
    search_catalog_page, MagentoCatalogProduct,
};
pub use client::{
    DownloadLinks, GraphicAudioClient, Product, DEFAULT_BASE_URL, LOGIN_PATH, PRODUCTS_PATH,
    REMOVE_PATH,
};
pub use detail::parse_product_detail;
pub use download::{
    fetch_title_materials, fetch_title_with_mode, TitleFetchRequest, GA_ACCESS_ENV, GA_FETCH_ENV,
};
pub use error::{GraphicAudioError, Result};
pub use guest::{
    guest_fetch_title, guest_fetch_title_rpc, guest_login, guest_login_rpc, guest_scan_page,
    resolve_access, resolve_access_base_url, resolve_bitrate, resolve_container,
    resolve_store_base_url,
};
pub use magento::{DownloadableProduct, LibraryItem, MagentoClient, DEFAULT_STORE_URL};
pub use options::{GraphicAudioAccess, GraphicAudioBitrate, GraphicAudioContainer};
pub use source::{GraphicAudioSource, ID as GRAPHICAUDIO_SOURCE_ID};
pub use sync::{collect_account_books, product_to_scan_book};

/// Splits a GraphicAudio genre line ("Fantasy, Science Fiction") into flat
/// genre labels.
///
/// # Arguments
///
/// * `line` - The genre text as the store prints it.
///
/// # Returns
///
/// One label per non-empty comma-separated name.
pub fn genre_labels(line: Option<&str>) -> Vec<bookclerk_plugin_sdk::GenreLabel> {
    line.into_iter()
        .flat_map(|line| line.split(','))
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(bookclerk_plugin_sdk::GenreLabel::flat)
        .collect()
}
