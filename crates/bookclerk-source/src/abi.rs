//! Host-side conversions between storefront types and the typed plugin ABI.
//!
//! Everything a guest also needs lives in [`bookclerk_storefront::abi`] and is
//! re-exported here. This module adds the conversions that touch host-only
//! types: [`DownloadOptions`] (built from the host configuration) and the
//! library rows a scan record becomes ([`NewBook`], [`ScannedTitle`]).

use std::path::PathBuf;

use bookclerk_library::{NewBook, ScannedTitle};
use bookclerk_plugin_abi as abi;
pub use bookclerk_storefront::abi::*;

use crate::options::DownloadOptions;
use bookclerk_storefront::CatalogHit;

/// The CDM provider as every guest call gets it: `off` when the operator
/// turned it off, otherwise absent. Naming the service takes the account
/// owner's permission, so only the fetch of that account adds it
/// ([`bookclerk_library::CdmService::as_wire`]).
fn widevine_cdm_provider_to_abi(provider: Option<&str>) -> Option<String> {
    bookclerk_library::CdmService::from_setting(provider)
        .is_none()
        .then(|| "off".into())
}

impl From<&DownloadOptions> for abi::FetchOptions {
    /// Only fetch-time knobs cross the ABI; packaging / naming stays host-side.
    fn from(download: &DownloadOptions) -> Self {
        Self {
            widevine: download.widevine,
            xhe_aac: download.xhe_aac,
            widevine_cdm_path: download
                .widevine_cdm
                .as_ref()
                .map(|p| p.display().to_string()),
            widevine_cdm_provider: widevine_cdm_provider_to_abi(
                download.widevine_cdm_provider.as_deref(),
            ),
            download_cover: download.download_cover,
            download_pdf: download.download_pdf,
            cover_size: download.cover_size.clone(),
            chapter_layout: download.chapter_layout.clone(),
            strip_audible_brand_audio: download.strip_audible_brand_audio,
            download_clips_bookmarks: download.download_clips_bookmarks,
            // Retired: a kept encrypted download plays only with its keys.
            retain_aax_file: false,
            download_speed_limit_kbps: download.download_speed_limit_kbps,
            save_metadata_json: download.save_metadata_json,
        }
    }
}

impl DownloadOptions {
    /// Guest-side reconstruction: host defaults overlaid with the fetch knobs
    /// the host sent in [`abi::FetchTitleParams::fetch`].
    #[must_use]
    pub fn from_fetch_options(fetch: &abi::FetchOptions) -> Self {
        let mut options = Self::default();
        options.apply_fetch_options(fetch);
        options
    }

    /// Overlays wire fetch knobs onto these options (packaging knobs untouched).
    pub fn apply_fetch_options(&mut self, fetch: &abi::FetchOptions) {
        self.widevine = fetch.widevine;
        self.xhe_aac = fetch.xhe_aac;
        self.widevine_cdm = fetch.widevine_cdm_path.as_deref().map(PathBuf::from);
        self.widevine_cdm_provider = fetch.widevine_cdm_provider.clone();
        self.download_cover = fetch.download_cover;
        self.download_pdf = fetch.download_pdf;
        if !fetch.cover_size.is_empty() {
            self.cover_size = fetch.cover_size.clone();
        }
        if !fetch.chapter_layout.is_empty() {
            self.chapter_layout = fetch.chapter_layout.clone();
        }
        self.strip_audible_brand_audio = fetch.strip_audible_brand_audio;
        self.download_clips_bookmarks = fetch.download_clips_bookmarks;
        self.download_speed_limit_kbps = fetch.download_speed_limit_kbps;
        self.save_metadata_json = fetch.save_metadata_json;
    }
}

/// The title a scan record describes: its scan fields, its listing, and the
/// store's synopsis and cover.
///
/// The listing is `None` when the record fails listing validation (the
/// library then derives the title's listing from its scan fields); see
/// [`scan_book_to_new`] for when no title is returned at all.
///
/// # Arguments
///
/// * `plugin_id` - The plugin that produced the record; it owns the listing.
/// * `book` - The scan record as the guest returned it.
#[must_use]
pub fn scanned_title(plugin_id: &str, book: abi::ScanBook) -> Option<ScannedTitle> {
    let mut draft = bookclerk_storefront::listing::scan_book_draft(&book);
    draft.plugin_key = plugin_id.to_string();
    let listing = match bookclerk_resolve::Listing::from_draft(&draft) {
        Ok(listing) => Some(listing),
        Err(err) => {
            tracing::warn!(
                plugin = plugin_id,
                product_id = %book.product_id,
                error = %err,
                "scan record is not a valid listing; deriving it from the scan fields"
            );
            None
        }
    };
    let is_explicit = bookclerk_storefront::abi::explicitness_to_flag(book.explicitness);
    let description = book.description.clone();
    let cover_url = served_cover(book.cover_url.as_deref());
    let entitlement = scan_entitlement(book.entitlement);
    let access = scan_access(book.access);
    let book = scan_book_to_new(plugin_id, book)?;
    Some(ScannedTitle {
        book,
        listing,
        is_explicit,
        description,
        cover_url,
        entitlement,
        access,
    })
}

/// A cover address as the library keeps one: only an address the cover
/// routes would serve, since the edition keeps the first cover it gets and
/// another one would hide a usable cover.
fn served_cover(url: Option<&str>) -> Option<String> {
    url.and_then(bookclerk_storefront::records::sample_url)
        .filter(|url| bookclerk_cover::token::is_coverable(url))
}

/// The title a catalog record of an open store describes, held by
/// `account_id` for free, as a scan would record it.
///
/// # Arguments
///
/// * `plugin_id` - The plugin that produced the record; it owns the listing.
/// * `account_id` - The library's account for that store.
/// * `marketplace` - The marketplace the store was asked about.
/// * `hit` - The catalog record.
///
/// # Returns
///
/// `None` for a record of anything but an audio edition of a named kind,
/// or that is not a valid listing.
#[must_use]
pub fn free_title(
    plugin_id: &str,
    account_id: &str,
    marketplace: &str,
    hit: &CatalogHit,
) -> Option<ScannedTitle> {
    use bookclerk_storefront::records;
    if hit.media_kind != records::MediaKind::Audio {
        return None;
    }
    let mut draft = bookclerk_storefront::listing::catalog_hit_draft(hit, marketplace);
    draft.plugin_key = plugin_id.to_string();
    let listing = bookclerk_resolve::Listing::from_draft(&draft)
        .map_err(|err| {
            tracing::warn!(
                plugin = plugin_id,
                product_id = %hit.product_id,
                error = %err,
                "catalog record is not a valid listing"
            );
        })
        .ok()?;
    let hit = hit.clone().decode_html_entities();
    let has_parent = hit
        .parent_product_id
        .as_deref()
        .is_some_and(|id| !id.trim().is_empty());
    let content_kind = records::content_kind(hit.work_kind, has_parent)?;
    Some(ScannedTitle {
        book: NewBook {
            plugin_key: String::new(),
            source: plugin_id.to_string(),
            account_id: account_id.to_string(),
            asin: hit.asin_in(marketplace),
            isbn: hit.isbn(),
            marketplace: marketplace.to_string(),
            authors: hit.authors(),
            narrators: hit.narrators(),
            series: hit.series(),
            series_index: hit.series_index(),
            series_asin: hit
                .series_entries
                .first()
                .and_then(|entry| entry.store_series_id.clone())
                .filter(|id| !id.trim().is_empty()),
            purchased_at: None,
            length_minutes: hit.length_minutes,
            is_abridged: hit.is_abridged == Some(true),
            content_kind: content_kind.to_string(),
            published_at: hit.published_at.as_deref().and_then(parse_rfc3339),
            title: hit.title,
            publisher: hit.publisher,
            categories: hit.categories,
            subtitle: hit.subtitle,
            product_id: hit.product_id,
        },
        listing: Some(listing),
        is_explicit: hit.is_explicit,
        description: hit.description,
        cover_url: served_cover(hit.cover_url.as_deref()),
        entitlement: bookclerk_resolve::Entitlement::Free,
        access: bookclerk_resolve::HoldingAccess::Available,
    })
}

/// The entitlement a scan row's terms record; a purchase when the
/// storefront did not say.
fn scan_entitlement(entitlement: abi::ScanEntitlement) -> bookclerk_resolve::Entitlement {
    use bookclerk_resolve::Entitlement;
    match entitlement {
        abi::ScanEntitlement::Unspecified | abi::ScanEntitlement::Purchase => Entitlement::Purchase,
        abi::ScanEntitlement::Membership => Entitlement::Plus,
        abi::ScanEntitlement::Loan => Entitlement::Loan,
        abi::ScanEntitlement::Free => Entitlement::Free,
    }
}

/// The access a scan row records; available when the storefront did not
/// say, so a store that never reports access acquires as before.
fn scan_access(access: abi::HoldingAccess) -> bookclerk_resolve::HoldingAccess {
    match access {
        abi::HoldingAccess::Unspecified | abi::HoldingAccess::Available => {
            bookclerk_resolve::HoldingAccess::Available
        }
        abi::HoldingAccess::Ended => bookclerk_resolve::HoldingAccess::Ended,
    }
}

/// Maps a guest scan row onto the [`NewBook`] fields the library records
/// for a title (its account, store text and, when the structured listing
/// is refused, the listing they describe), forcing `source` to the plugin
/// id so a guest can never claim another storefront's titles. The
/// owning `plugin_key` is stamped by the [`bookclerk_library::SourceScope`]
/// on write.
///
/// Credits join by role, the first ISBN and ASIN fill the identifier
/// columns (normalised), the first series entry fills the series columns,
/// and the work kind (with whether the record names a parent show) becomes
/// `content_kind`. An episode with no store
/// series id names its show through `parent_product_id`, which fills
/// `series_asin` so the episode is filed under the show.
///
/// The ASIN columns take an ASIN scoped to the book's marketplace, or an
/// unscoped one, before an ASIN from another marketplace.
///
/// # Returns
///
/// `None` for a record with a blank product id, which would overwrite
/// another blank title, for a record that leaves a kind unspecified (the
/// host refuses those), and for an ebook or print edition, which the
/// library does not store yet.
#[must_use]
pub fn scan_book_to_new(plugin_id: &str, book: abi::ScanBook) -> Option<NewBook> {
    use bookclerk_storefront::records::{self, CreditRole, IdentifierScheme};
    match book.media_kind {
        abi::MediaKind::Audio => {}
        abi::MediaKind::Unspecified | abi::MediaKind::Ebook | abi::MediaKind::Print => return None,
    }
    if book.expression_kind == abi::ExpressionKind::Unspecified {
        return None;
    }
    let has_parent = book
        .parent_product_id
        .as_deref()
        .is_some_and(|id| !id.trim().is_empty());
    let content_kind = records::content_kind(book.work_kind, has_parent)?;
    if book.product_id.trim().is_empty() {
        return None;
    }
    let non_blank = |id: &String| !id.trim().is_empty();
    let series = book.series_entries.into_iter().next();
    let series_asin = series
        .as_ref()
        .and_then(|entry| entry.store_series_id.clone())
        .filter(non_blank)
        .or_else(|| {
            (book.work_kind == abi::WorkKind::Podcast)
                .then_some(book.parent_product_id)
                .flatten()
                .filter(non_blank)
        });
    let marketplace = book.marketplace.unwrap_or_else(|| String::from("us"));
    Some(NewBook {
        plugin_key: String::new(),
        source: plugin_id.to_string(),
        account_id: book.account_id,
        asin: records::asin_for_marketplace(&book.identifiers, &marketplace),
        isbn: records::identifier_value(&book.identifiers, IdentifierScheme::Isbn),
        marketplace,
        title: book.title,
        authors: records::joined_names(&book.credits, CreditRole::Author),
        narrators: records::joined_names(&book.credits, CreditRole::Narrator),
        series_index: series.as_ref().and_then(|entry| entry.position.clone()),
        series_asin,
        series: series.map(|entry| entry.name),
        purchased_at: book.purchased_at.as_deref().and_then(parse_rfc3339),
        publisher: book.publisher,
        length_minutes: book.length_minutes,
        is_abridged: book.abridgement == abi::Abridgement::Abridged,
        content_kind: content_kind.to_string(),
        categories: bookclerk_plugin_abi::genre_labels::genre_labels_text(&book.genres),
        subtitle: book.subtitle,
        published_at: book.published_at.as_deref().and_then(parse_rfc3339),
        product_id: book.product_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_catalog_record_becomes_a_free_title() {
        use bookclerk_storefront::records;
        let credit = records::credit("Jane Austen", records::CreditRole::Author).unwrap();
        let hit = CatalogHit {
            product_id: "86".into(),
            title: "Emma &amp; Co".into(),
            media_kind: records::MediaKind::Audio,
            work_kind: records::WorkKind::Book,
            expression_kind: records::ExpressionKind::Narration,
            credits: vec![credit],
            identifiers: records::identifier(
                records::IdentifierScheme::SourceEdition,
                "librivox:86",
                None,
            )
            .into_iter()
            .collect(),
            length_minutes: Some(990),
            cover_url: Some("http://plain.example/a.jpg".into()),
            ..CatalogHit::default()
        };
        let title = free_title("librivox", "acct", "us", &hit).unwrap();
        assert_eq!(title.book.title, "Emma & Co");
        assert_eq!(title.book.authors.as_deref(), Some("Jane Austen"));
        assert_eq!(title.book.account_id, "acct");
        assert_eq!(title.entitlement, bookclerk_resolve::Entitlement::Free);
        let listing = title.listing.unwrap();
        assert_eq!(listing.key.product_id, "86");
        let ids: Vec<&str> = listing
            .edition_identifiers()
            .map(|id| id.value.as_str())
            .collect();
        assert_eq!(ids, ["librivox:86"], "the source's own id is kept");
        assert_eq!(title.cover_url, None, "only https covers are served");
        for refused in [
            CatalogHit {
                media_kind: records::MediaKind::Ebook,
                ..hit.clone()
            },
            CatalogHit {
                product_id: String::new(),
                ..hit.clone()
            },
            CatalogHit {
                work_kind: records::WorkKind::Unspecified,
                ..hit.clone()
            },
        ] {
            assert!(free_title("librivox", "acct", "us", &refused).is_none());
        }
    }

    /// A scan record with every kind named: a narrated audiobook.
    fn audio_book() -> abi::ScanBook {
        abi::ScanBook {
            work_kind: abi::WorkKind::Book,
            expression_kind: abi::ExpressionKind::Narration,
            media_kind: abi::MediaKind::Audio,
            ..abi::ScanBook::default()
        }
    }

    #[test]
    fn scan_book_refuses_unspecified_kinds() {
        for book in [
            abi::ScanBook {
                work_kind: abi::WorkKind::Unspecified,
                ..audio_book()
            },
            abi::ScanBook {
                expression_kind: abi::ExpressionKind::Unspecified,
                ..audio_book()
            },
            abi::ScanBook {
                media_kind: abi::MediaKind::Unspecified,
                ..audio_book()
            },
        ] {
            let book = abi::ScanBook {
                product_id: "p".into(),
                ..book
            };
            assert!(scan_book_to_new("echo", book).is_none());
        }
    }

    #[test]
    fn scanned_title_carries_the_stores_synopsis() {
        let book = abi::ScanBook {
            account_id: "a".into(),
            product_id: "p".into(),
            title: "T".into(),
            description: Some("<p>Darrow is a Red.</p>".into()),
            ..audio_book()
        };
        let title = scanned_title("echo", book).expect("audiobook title");
        assert_eq!(
            title.description.as_deref(),
            Some("<p>Darrow is a Red.</p>")
        );
    }

    #[test]
    fn scanned_title_carries_the_stores_cover_when_the_host_could_load_it() {
        let overlong = format!(
            "https://covers.example/{}",
            "x".repeat(bookclerk_cover::token::MAX_URL_BYTES)
        );
        for (sent, kept) in [
            (
                Some(" https://covers.example/red.jpg "),
                Some("https://covers.example/red.jpg"),
            ),
            (Some("http://covers.example/red.jpg"), None),
            (Some("//covers.example/red.jpg"), None),
            (Some("https://covers.example/a b.jpg"), None),
            (Some("https://[covers.example/red.jpg"), None),
            (Some(&overlong), None),
            (Some(""), None),
            (None, None),
        ] {
            let book = abi::ScanBook {
                account_id: "a".into(),
                product_id: "p".into(),
                title: "T".into(),
                cover_url: sent.map(str::to_owned),
                ..audio_book()
            };
            let title = scanned_title("echo", book).expect("audiobook title");
            assert_eq!(title.cover_url.as_deref(), kept, "{sent:?}");
        }
    }

    #[test]
    fn scan_book_forces_plugin_source() {
        let book = abi::ScanBook {
            account_id: "a".into(),
            product_id: "p".into(),
            title: "T".into(),
            ..audio_book()
        };
        let new = scan_book_to_new("echo", book).expect("audiobook row");
        assert_eq!(new.source, "echo");
        assert_eq!(new.marketplace, "us");
        assert_eq!(new.content_kind, "book");
    }

    #[test]
    fn scan_book_maps_structured_records_onto_the_flat_row() {
        use crate::records::{self, CreditRole, IdentifierScheme, WorkKind};
        let mut credits = records::credits_from_names(["A One", "A Two"], CreditRole::Author);
        credits.extend(records::credits_from_names(["N One"], CreditRole::Narrator));
        let book = abi::ScanBook {
            account_id: "a".into(),
            product_id: "p".into(),
            title: "T".into(),
            marketplace: Some("uk".into()),
            identifiers: [
                records::identifier(IdentifierScheme::Asin, "B0ASIN", Some("uk")),
                records::identifier(IdentifierScheme::Isbn, "0-14-044913-2", None),
            ]
            .into_iter()
            .flatten()
            .collect(),
            credits,
            series_entries: vec![abi::SeriesEntry {
                name: "S".into(),
                position: Some("2".into()),
                store_series_id: Some("B0SERIES".into()),
            }],
            work_kind: WorkKind::Podcast,
            parent_product_id: Some("B0SHOW".into()),
            abridgement: abi::Abridgement::Abridged,
            published_at: Some("2020-01-02T00:00:00Z".into()),
            purchased_at: Some("not a date".into()),
            genres: vec![abi::GenreLabel::ladder([
                "Science Fiction & Fantasy",
                "Fantasy",
            ])],
            ..audio_book()
        };
        let new = scan_book_to_new("echo", book).expect("audiobook row");
        assert_eq!(new.authors.as_deref(), Some("A One, A Two"));
        assert_eq!(new.narrators.as_deref(), Some("N One"));
        assert_eq!(new.asin.as_deref(), Some("B0ASIN"));
        assert_eq!(new.isbn.as_deref(), Some("9780140449136"));
        assert_eq!(new.series.as_deref(), Some("S"));
        assert_eq!(new.series_index.as_deref(), Some("2"));
        assert_eq!(new.series_asin.as_deref(), Some("B0SERIES"));
        assert_eq!(new.content_kind, "episode");
        assert!(new.is_abridged);
        assert_eq!(new.marketplace, "uk");
        assert_eq!(
            new.published_at.map(rfc3339).as_deref(),
            Some("2020-01-02T00:00:00Z")
        );
        assert_eq!(new.purchased_at, None);
        assert_eq!(
            new.categories.as_deref(),
            Some("Science Fiction & Fantasy > Fantasy")
        );
    }

    /// A scan record's terms and access reach the scanned title; a store
    /// that says neither records an available purchase.
    #[test]
    fn a_scanned_title_carries_its_terms_and_access() {
        use bookclerk_resolve::{Entitlement, HoldingAccess};
        for (entitlement, stored) in [
            (abi::ScanEntitlement::Unspecified, Entitlement::Purchase),
            (abi::ScanEntitlement::Purchase, Entitlement::Purchase),
            (abi::ScanEntitlement::Membership, Entitlement::Plus),
            (abi::ScanEntitlement::Loan, Entitlement::Loan),
            (abi::ScanEntitlement::Free, Entitlement::Free),
        ] {
            assert_eq!(scan_entitlement(entitlement), stored);
        }
        for (access, stored) in [
            (abi::HoldingAccess::Unspecified, HoldingAccess::Available),
            (abi::HoldingAccess::Available, HoldingAccess::Available),
            (abi::HoldingAccess::Ended, HoldingAccess::Ended),
        ] {
            assert_eq!(scan_access(access), stored);
        }
    }

    /// A scan record's explicit flag reaches the scanned title.
    #[test]
    fn a_scanned_title_carries_the_explicit_flag() {
        for (explicitness, flag) in [
            (abi::Explicitness::Unknown, None),
            (abi::Explicitness::Clean, Some(false)),
            (abi::Explicitness::Explicit, Some(true)),
        ] {
            let book = abi::ScanBook {
                account_id: "a".into(),
                product_id: "p".into(),
                title: "T".into(),
                explicitness,
                ..audio_book()
            };
            let title = scanned_title("echo", book).expect("title");
            assert_eq!(title.is_explicit, flag);
        }
    }

    #[test]
    fn scan_book_skips_editions_that_are_never_acquired() {
        for media_kind in [abi::MediaKind::Ebook, abi::MediaKind::Print] {
            let book = abi::ScanBook {
                product_id: "p".into(),
                media_kind,
                ..audio_book()
            };
            assert!(scan_book_to_new("echo", book).is_none());
        }
        let podcast = abi::ScanBook {
            product_id: "p".into(),
            media_kind: abi::MediaKind::Audio,
            ..audio_book()
        };
        assert!(scan_book_to_new("echo", podcast).is_some());
    }

    #[test]
    fn episode_parent_fills_the_series_id_only_when_none_is_given() {
        let episode = |series_entries| abi::ScanBook {
            product_id: "ep".into(),
            work_kind: abi::WorkKind::Podcast,
            parent_product_id: Some("B0SHOW".into()),
            series_entries,
            ..audio_book()
        };
        let new = scan_book_to_new("echo", episode(Vec::new())).expect("episode row");
        assert_eq!(new.series_asin.as_deref(), Some("B0SHOW"));
        let named = vec![abi::SeriesEntry {
            name: "Show".into(),
            position: None,
            store_series_id: Some("B0OTHER".into()),
        }];
        let new = scan_book_to_new("echo", episode(named)).expect("episode row");
        assert_eq!(new.series_asin.as_deref(), Some("B0OTHER"));
        let book = abi::ScanBook {
            product_id: "b".into(),
            parent_product_id: Some("B0SHOW".into()),
            ..audio_book()
        };
        let new = scan_book_to_new("echo", book).expect("book row");
        assert_eq!(new.series_asin, None);
    }

    #[test]
    fn scan_book_skips_blank_product_ids() {
        let book = abi::ScanBook {
            product_id: "  ".into(),
            ..audio_book()
        };
        assert!(scan_book_to_new("echo", book).is_none());
    }

    #[test]
    fn blank_series_ids_fall_back_to_the_episode_parent() {
        let book = abi::ScanBook {
            product_id: "ep".into(),
            work_kind: abi::WorkKind::Podcast,
            parent_product_id: Some("B0SHOW".into()),
            series_entries: vec![abi::SeriesEntry {
                name: "Show".into(),
                position: None,
                store_series_id: Some(" ".into()),
            }],
            ..audio_book()
        };
        let new = scan_book_to_new("echo", book).expect("episode row");
        assert_eq!(new.series_asin.as_deref(), Some("B0SHOW"));
        let blank_parent = abi::ScanBook {
            product_id: "ep".into(),
            work_kind: abi::WorkKind::Podcast,
            parent_product_id: Some(String::new()),
            ..audio_book()
        };
        let new = scan_book_to_new("echo", blank_parent).expect("episode row");
        assert_eq!(new.series_asin, None);
    }

    #[test]
    fn scan_book_takes_the_asin_of_its_marketplace() {
        use crate::records::{self, IdentifierScheme};
        let book = abi::ScanBook {
            product_id: "p".into(),
            marketplace: Some("uk".into()),
            identifiers: [
                records::identifier(IdentifierScheme::Asin, "B0US", Some("us")),
                records::identifier(IdentifierScheme::Asin, "B0UK", Some("uk")),
            ]
            .into_iter()
            .flatten()
            .collect(),
            ..audio_book()
        };
        let new = scan_book_to_new("echo", book).expect("book row");
        assert_eq!(new.asin.as_deref(), Some("B0UK"));
    }

    #[test]
    fn fetch_options_never_name_a_cdm_service_by_themselves() {
        let mut download = DownloadOptions {
            widevine_cdm_provider: Some(String::new()),
            ..DownloadOptions::default()
        };
        let fetch = abi::FetchOptions::from(&download);
        assert_eq!(fetch.widevine_cdm_provider.as_deref(), Some("off"));
        for service in [None, Some("https://cdm.example/".to_string())] {
            download.widevine_cdm_provider = service;
            assert!(abi::FetchOptions::from(&download)
                .widevine_cdm_provider
                .is_none());
        }
        download.cover_size = "1215".into();
        let fetch = abi::FetchOptions::from(&download);
        let rebuilt = DownloadOptions::from_fetch_options(&fetch);
        assert_eq!(rebuilt.cover_size, "1215");
    }
}

/// The stream a store's quality offer names, as the upgrade rule compares
/// it ([`bookclerk_library::quality::is_upgrade`]).
///
/// # Returns
///
/// `None` for an answer that is not `found` or names no codec, which the
/// host treats as "the store did not say".
#[must_use]
pub fn offered_stream(
    answer: &abi::TitleQualityOffer,
) -> Option<bookclerk_library::quality::StreamQuality> {
    use bookclerk_tags::{AacProfile, AudioCodec};
    if !answer.found {
        return None;
    }
    let offer = &answer.offer;
    let codec = match offer.codec {
        abi::OfferedCodec::Unknown => return None,
        abi::OfferedCodec::Aac => AudioCodec::Aac,
        abi::OfferedCodec::Alac => AudioCodec::Alac,
        abi::OfferedCodec::Flac => AudioCodec::Flac,
        abi::OfferedCodec::Mp3 => AudioCodec::Mp3,
        abi::OfferedCodec::Opus => AudioCodec::Opus,
        abi::OfferedCodec::Vorbis => AudioCodec::Vorbis,
        abi::OfferedCodec::Eac3 => AudioCodec::Eac3,
        abi::OfferedCodec::Ac4 => AudioCodec::Ac4,
    };
    let aac_profile = match offer.aac_profile {
        abi::OfferedAacProfile::Unknown => None,
        abi::OfferedAacProfile::Lc => Some(AacProfile::Lc),
        abi::OfferedAacProfile::He => Some(AacProfile::He),
        abi::OfferedAacProfile::HeV2 => Some(AacProfile::HeV2),
        abi::OfferedAacProfile::Xhe => Some(AacProfile::Xhe),
    };
    Some(bookclerk_library::quality::StreamQuality {
        codec,
        aac_profile,
        bitrate_kbps: offer.bitrate_kbps,
    })
}

#[cfg(test)]
mod offered_stream_tests {
    use super::*;
    use bookclerk_tags::{AacProfile, AudioCodec};

    #[test]
    fn a_found_offer_reads_as_its_stream_and_others_as_unknown() {
        let answer = abi::TitleQualityOffer {
            found: true,
            offer: abi::QualityOffer {
                codec: abi::OfferedCodec::Aac,
                aac_profile: abi::OfferedAacProfile::Xhe,
                bitrate_kbps: Some(137),
                sample_rate_hz: Some(44_100),
                channels: Some(2),
            },
        };
        assert_eq!(
            offered_stream(&answer),
            Some(bookclerk_library::quality::StreamQuality {
                codec: AudioCodec::Aac,
                aac_profile: Some(AacProfile::Xhe),
                bitrate_kbps: Some(137),
            })
        );
        let unfound = abi::TitleQualityOffer {
            found: false,
            ..answer.clone()
        };
        assert_eq!(offered_stream(&unfound), None);
        let mut nameless = answer;
        nameless.offer.codec = abi::OfferedCodec::Unknown;
        assert_eq!(offered_stream(&nameless), None);
        for (codec, want) in [
            (abi::OfferedCodec::Alac, AudioCodec::Alac),
            (abi::OfferedCodec::Flac, AudioCodec::Flac),
            (abi::OfferedCodec::Mp3, AudioCodec::Mp3),
            (abi::OfferedCodec::Opus, AudioCodec::Opus),
            (abi::OfferedCodec::Vorbis, AudioCodec::Vorbis),
            (abi::OfferedCodec::Eac3, AudioCodec::Eac3),
            (abi::OfferedCodec::Ac4, AudioCodec::Ac4),
        ] {
            let answer = abi::TitleQualityOffer {
                found: true,
                offer: abi::QualityOffer {
                    codec,
                    ..abi::QualityOffer::default()
                },
            };
            assert_eq!(offered_stream(&answer).map(|s| s.codec), Some(want));
        }
        for (profile, want) in [
            (abi::OfferedAacProfile::Lc, AacProfile::Lc),
            (abi::OfferedAacProfile::He, AacProfile::He),
            (abi::OfferedAacProfile::HeV2, AacProfile::HeV2),
        ] {
            let answer = abi::TitleQualityOffer {
                found: true,
                offer: abi::QualityOffer {
                    codec: abi::OfferedCodec::Aac,
                    aac_profile: profile,
                    ..abi::QualityOffer::default()
                },
            };
            assert_eq!(
                offered_stream(&answer).and_then(|s| s.aac_profile),
                Some(want)
            );
        }
    }
}
