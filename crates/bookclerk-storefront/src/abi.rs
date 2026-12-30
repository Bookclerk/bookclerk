//! Conversions between host storefront types and the typed Cap'n Proto plugin
//! ABI ([`bookclerk_plugin_abi`]).
//!
//! # Audience
//!
//! The plugin host (`ExternalSource`) and every native storefront guest. Both
//! sides speak the same generated structs, so the mapping lives here once
//! instead of being copied into each plugin crate.
//!
//! Wire optionality follows the ABI convention: empty text / zero numbers mean
//! "absent" and project to `Option::None` on this side.

use std::path::{Path, PathBuf};

use bookclerk_plugin_abi as abi;
use bookclerk_plugin_abi::genre_labels::{
    bounded_genre_labels, genre_labels_from_text, genre_labels_text,
};
use chrono::{DateTime, Datelike, Utc};

use crate::money::{CreditSale, OfferTerms};
use crate::types::{
    CatalogHit, CatalogSearchField, CatalogSearchOpts, CatalogSearchSort, EntityPage, ExpandSeed,
    FetchedPdf, LoginOptions, PlainAudioPart, PlainFetch, PricedAnswer, PricedListing,
    PurchaseHintOpts, SourceAccount, SourcePurchaseHint, StoreRecords, TimelineCut,
};

/// `limit` sent for the host's `ContentSource::list_deals` when the caller omits one.
pub const DEFAULT_LIST_DEALS_LIMIT: u32 = 20;

/// Host-side registry sort key for guests that leave `sortKey` at zero.
pub const DEFAULT_EXTERNAL_SORT_KEY: u32 = 200;

/// Saturating `usize` → `u32` for wire counters.
fn count_u32(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

/// Saturating `u32` → `usize` for wire counters.
fn count_usize(value: u32) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

impl From<SourceAccount> for abi::SourceAccount {
    fn from(account: SourceAccount) -> Self {
        Self {
            account_id: account.account_id,
            source: account.source,
            marketplace: account.marketplace,
            label: account.label,
            scan_enabled: account.scan_enabled,
        }
    }
}

impl From<abi::SourceAccount> for SourceAccount {
    fn from(account: abi::SourceAccount) -> Self {
        Self {
            account_id: account.account_id,
            source: account.source,
            marketplace: account.marketplace,
            label: account.label,
            scan_enabled: account.scan_enabled,
        }
    }
}

/// The reply key of the `index`-th (0-based) audio part: `part-0001`, `part-0002`, ...
#[must_use]
pub fn part_key(index: usize) -> String {
    format!("part-{:04}", index.saturating_add(1))
}

/// Reply key of an assembled whole-edition file.
pub const WHOLE_KEY: &str = "whole";
/// Reply key of the cover image.
pub const COVER_KEY: &str = "cover";
/// Reply key of the store's catalog record.
pub const CATALOG_RECORD_KEY: &str = "catalog-record";
/// Reply key of the companion PDF.
pub const COMPANION_PDF_KEY: &str = "companion-pdf";
/// Reply key of the account's annotations.
pub const ANNOTATIONS_KEY: &str = "annotations";

/// Turns a guest's finished fetch into the streamed wire reply.
///
/// Each file gets a stable key ([`part_key`], [`WHOLE_KEY`], [`COVER_KEY`],
/// [`CATALOG_RECORD_KEY`], [`ANNOTATIONS_KEY`], [`COMPANION_PDF_KEY`]) and `file` makes its stream
/// (normally `bookclerk_plugin_sdk::FetchScratch::file`). An assembled M4B
/// is the whole edition, so when one is set the parts it was built from are
/// left out. Titles, durations and content types are filled in here. A
/// companion PDF the guest could not download becomes a body that fails
/// with the reason, so the host records that the title's PDF is missing.
///
/// # Arguments
///
/// * `plain` - The guest's fetch, with every file finished on disk.
/// * `file` - Makes one file's stream from its key, role and path.
///
/// # Returns
///
/// The wire reply.
///
/// # Errors
///
/// Returns the first error `file` returns.
pub fn into_wire_fetch<E>(
    plain: PlainFetch,
    mut file: impl FnMut(&str, abi::FetchedFileRole, &Path) -> Result<abi::FetchedStream, E>,
) -> Result<abi::PlainFetch, E> {
    let mut files: Vec<abi::FetchedStream> = Vec::new();
    match plain.m4b_path {
        Some(m4b) => files.push(abi::FetchedStream {
            content_type: Some("audio/mp4".into()),
            ..file(WHOLE_KEY, abi::FetchedFileRole::Whole, &m4b)?
        }),
        None => {
            for (index, part) in plain.parts.into_iter().enumerate() {
                let stream = file(&part_key(index), abi::FetchedFileRole::Part, &part.path)?;
                files.push(abi::FetchedStream {
                    title: part.title,
                    duration_ms: part.duration_ms,
                    content_type: stream
                        .content_type
                        .clone()
                        .or_else(|| content_type_of(&part.path)),
                    ..stream
                });
            }
        }
    }
    if let Some(cover) = plain.cover_path {
        let stream = file(COVER_KEY, abi::FetchedFileRole::Cover, &cover)?;
        files.push(abi::FetchedStream {
            content_type: stream
                .content_type
                .clone()
                .or_else(|| content_type_of(&cover)),
            ..stream
        });
    }
    if let Some(record) = plain.store_records.catalog_record {
        files.push(abi::FetchedStream {
            content_type: Some("application/json".into()),
            ..file(
                CATALOG_RECORD_KEY,
                abi::FetchedFileRole::CatalogRecord,
                &record,
            )?
        });
    }
    if let Some(annotations) = plain.store_records.annotations {
        files.push(abi::FetchedStream {
            content_type: Some("application/json".into()),
            ..file(
                ANNOTATIONS_KEY,
                abi::FetchedFileRole::Annotations,
                &annotations,
            )?
        });
    }
    // Last: the host drains in list order, and a PDF that fails or does not
    // fit must not cost the title anything before it.
    if let Some(pdf) = plain.companion_pdf {
        files.push(companion_pdf_file(pdf, |path| {
            file(COMPANION_PDF_KEY, abi::FetchedFileRole::CompanionPdf, path)
        })?);
    }
    Ok(abi::PlainFetch {
        media_kind: abi::MediaKind::Audio,
        files,
        chapters: plain
            .chapters
            .into_iter()
            .map(|(title, start_ms)| abi::ChapterMarker { title, start_ms })
            .collect(),
        chapter_kind: plain.chapter_kind,
        pdf_url: None,
        // A guest that refreshed the account's credentials sets them on
        // the ABI value it answers with.
        refreshed_credentials: None,
        lead_in_cut_ms: plain.timeline_cut.map_or(0, |cut| cut.lead_in_ms),
        tail_cut_ms: plain.timeline_cut.map_or(0, |cut| cut.tail_ms),
    })
}

/// The `companionPdf` reply file for how a guest's PDF download came out. A
/// download that failed becomes a body that fails with the reason when the
/// host opens it, so the host records that the title's PDF is missing.
///
/// # Arguments
///
/// * `pdf` - The guest's download.
/// * `file` - Makes the stream of a downloaded PDF from its path.
///
/// # Errors
///
/// Returns the error `file` returns.
fn companion_pdf_file<E>(
    pdf: FetchedPdf,
    file: impl FnOnce(&Path) -> Result<abi::FetchedStream, E>,
) -> Result<abi::FetchedStream, E> {
    Ok(match pdf {
        FetchedPdf::File(path) => abi::FetchedStream {
            content_type: Some("application/pdf".into()),
            ..file(&path)?
        },
        FetchedPdf::Failed(reason) => failed_pdf(abi::PluginError::unavailable(reason)),
        FetchedPdf::RateLimited(retry_after) => failed_pdf(abi::PluginError::rate_limited(
            "the store asked to slow down",
            retry_after,
        )),
    })
}

/// The `companionPdf` file of a PDF that could not be downloaded: its body
/// fails with `err` when the host opens it.
///
/// # Arguments
///
/// * `err` - Why there is no PDF.
fn failed_pdf(err: abi::PluginError) -> abi::FetchedStream {
    abi::FetchedStream {
        key: COMPANION_PDF_KEY.into(),
        role: abi::FetchedFileRole::CompanionPdf,
        body: abi::FetchBody::lazy(move || async move { Err(err) }),
        ..abi::FetchedStream::default()
    }
}

/// The media type a store file's extension names, so the host can name
/// the drained copy (its keys carry no extension).
///
/// # Arguments
///
/// * `path` - The file in the guest's scratch folder.
///
/// # Returns
///
/// The media type, or `None` for an extension this table does not know.
fn content_type_of(path: &Path) -> Option<String> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let mime = match ext.as_str() {
        "mp3" => "audio/mpeg",
        "m4a" | "m4b" | "mp4" => "audio/mp4",
        "aac" => "audio/aac",
        "flac" => "audio/flac",
        "ogg" | "oga" => "audio/ogg",
        "opus" => "audio/opus",
        "wav" => "audio/wav",
        "wma" => "audio/x-ms-wma",
        "mka" | "mkv" => "audio/x-matroska",
        "webm" => "audio/webm",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        _ => return None,
    };
    Some(mime.to_string())
}

/// Why a fetch the guest answered cannot become a host [`PlainFetch`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchConversionError {
    /// The host acquires audio editions only today; the fetch carried
    /// another carrier.
    CarrierNotAcquired(abi::MediaKind),
}

impl std::fmt::Display for FetchConversionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CarrierNotAcquired(kind) => {
                write!(f, "the host does not acquire {kind:?} editions yet")
            }
        }
    }
}

impl std::error::Error for FetchConversionError {}

impl PlainFetch {
    /// Maps a validated wire fetch ([`abi::validate_plain_fetch`]) whose
    /// bodies the host has drained onto the host's audio fetch: `part`s in
    /// order, the `whole` file as the M4B, the `cover`, the store records and
    /// the companion PDF. A `companionPdf` the host could not drain is
    /// `failed_pdf`, whatever `path_of` says; the retired `pdfUrl` is
    /// dropped.
    ///
    /// # Arguments
    ///
    /// * `plain` - The reply, bodies already drained.
    /// * `path_of` - Where the host wrote each file.
    /// * `failed_pdf` - How draining the `companionPdf` failed, when it did.
    ///
    /// # Returns
    ///
    /// The host fetch.
    ///
    /// # Errors
    ///
    /// Returns [`FetchConversionError::CarrierNotAcquired`] for a carrier
    /// other than audio.
    pub fn from_drained(
        plain: abi::PlainFetch,
        mut path_of: impl FnMut(&abi::FetchedStream) -> PathBuf,
        failed_pdf: Option<FetchedPdf>,
    ) -> Result<Self, FetchConversionError> {
        if plain.media_kind != abi::MediaKind::Audio {
            return Err(FetchConversionError::CarrierNotAcquired(plain.media_kind));
        }
        let mut parts = Vec::new();
        let mut m4b_path = None;
        let mut cover_path = None;
        let mut store_records = StoreRecords::default();
        let mut companion_pdf = failed_pdf;
        for file in plain.files {
            let path = path_of(&file);
            match file.role {
                abi::FetchedFileRole::Part => parts.push(PlainAudioPart {
                    path,
                    title: file.title,
                    duration_ms: file.duration_ms,
                }),
                abi::FetchedFileRole::Whole => m4b_path = Some(path),
                abi::FetchedFileRole::Cover => cover_path = Some(path),
                abi::FetchedFileRole::CatalogRecord => store_records.catalog_record = Some(path),
                abi::FetchedFileRole::Annotations => store_records.annotations = Some(path),
                abi::FetchedFileRole::CompanionPdf => {
                    companion_pdf.get_or_insert(FetchedPdf::File(path));
                }
                // The plugin host expands archives into parts before it
                // maps the reply; one that reaches here has no audio to give.
                abi::FetchedFileRole::Archive | abi::FetchedFileRole::Unspecified => {}
            }
        }
        Ok(Self {
            parts,
            m4b_path,
            cover_path,
            chapters: plain
                .chapters
                .into_iter()
                .map(|marker| (marker.title, marker.start_ms))
                .collect(),
            chapter_kind: plain.chapter_kind,
            companion_pdf,
            store_records,
            timeline_cut: Some(TimelineCut::bounded(
                plain.lead_in_cut_ms,
                plain.tail_cut_ms,
            )),
        })
    }
}

/// Tri-state abridgement flag ↔ the host's `Option<bool>`.
#[must_use]
pub fn abridgement_from_flag(is_abridged: Option<bool>) -> abi::Abridgement {
    match is_abridged {
        None => abi::Abridgement::Unknown,
        Some(false) => abi::Abridgement::Unabridged,
        Some(true) => abi::Abridgement::Abridged,
    }
}

/// Host `Option<bool>` view of the wire tri-state abridgement flag.
#[must_use]
pub fn abridgement_to_flag(abridgement: abi::Abridgement) -> Option<bool> {
    match abridgement {
        abi::Abridgement::Unknown => None,
        abi::Abridgement::Unabridged => Some(false),
        abi::Abridgement::Abridged => Some(true),
    }
}

/// Tri-state explicit flag ↔ the host's `Option<bool>`.
#[must_use]
pub fn explicitness_from_flag(is_explicit: Option<bool>) -> abi::Explicitness {
    match is_explicit {
        None => abi::Explicitness::Unknown,
        Some(false) => abi::Explicitness::Clean,
        Some(true) => abi::Explicitness::Explicit,
    }
}

/// Host `Option<bool>` view of the wire tri-state explicit flag.
#[must_use]
pub fn explicitness_to_flag(explicitness: abi::Explicitness) -> Option<bool> {
    match explicitness {
        abi::Explicitness::Unknown => None,
        abi::Explicitness::Clean => Some(false),
        abi::Explicitness::Explicit => Some(true),
    }
}

impl From<CreditSale> for abi::CreditSale {
    fn from(sale: CreditSale) -> Self {
        match sale {
            CreditSale::Unknown => Self::Unknown,
            CreditSale::Accepted => Self::Accepted,
            CreditSale::Refused => Self::Refused,
        }
    }
}

impl From<abi::CreditSale> for CreditSale {
    fn from(sale: abi::CreditSale) -> Self {
        match sale {
            abi::CreditSale::Unknown => Self::Unknown,
            abi::CreditSale::Accepted => Self::Accepted,
            abi::CreditSale::Refused => Self::Refused,
        }
    }
}

/// The wire's credit sale; what the store did not say is absent.
fn known_credit_sale(sale: CreditSale) -> Option<abi::CreditSale> {
    (sale != CreditSale::Unknown).then(|| sale.into())
}

/// A wire time as UTC; anything but an RFC 3339 time is absent. So is a time
/// whose offset moves it out of the years 0 to 9999, which RFC 3339 text
/// could not state again.
fn wire_time(text: Option<&str>) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text?)
        .ok()
        .map(|at| at.to_utc())
        .filter(|at| (0..=9999).contains(&at.year()))
}

/// Zero for a `FREE` label: a zero price crosses the wire as absent, so only
/// its label says that the title is free.
fn free_price(label: Option<&str>) -> Option<i64> {
    label?.trim().eq_ignore_ascii_case("free").then_some(0)
}

impl From<CatalogHit> for abi::CatalogHit {
    fn from(hit: CatalogHit) -> Self {
        Self {
            product_id: hit.product_id,
            title: hit.title,
            url: hit.url,
            cover_url: hit.cover_url,
            origin: hit.origin,
            subtitle: hit.subtitle,
            description: hit.description,
            publisher: hit.publisher,
            length_minutes: hit.length_minutes,
            published_at: hit.published_at,
            genres: if hit.genres.is_empty() {
                hit.categories
                    .as_deref()
                    .map(genre_labels_from_text)
                    .unwrap_or_default()
            } else {
                hit.genres
            },
            language: hit.language,
            price_cents: hit.price_cents,
            currency: hit.currency,
            price_label: hit.price_label,
            rating_overall: hit.rating_overall,
            rating_count: hit.rating_count,
            rating_performance: hit.rating_performance,
            rating_story: hit.rating_story,
            review_count: hit.review_count,
            abridgement: abridgement_from_flag(hit.is_abridged),
            work_kind: hit.work_kind,
            expression_kind: hit.expression_kind,
            media_kind: hit.media_kind,
            identifiers: hit.identifiers,
            credits: hit.credits,
            series_entries: hit.series_entries,
            parent_product_id: hit.parent_product_id,
            rank_hint: hit.rank_hint.filter(|rank| *rank > 0),
            explicitness: explicitness_from_flag(hit.is_explicit),
            sample_url: hit.sample_url,
            regular_price_cents: hit.terms.regular_price_cents,
            regular_price_label: hit.terms.regular_price_label,
            sale_ends_at: hit.terms.sale_ends_at.map(|at| at.to_rfc3339()),
            credit_price: hit.terms.credit_price,
            credit_sale: known_credit_sale(hit.terms.credit_sale),
            member_price_cents: hit.member_price_cents,
            member_price_label: hit.member_price_label,
        }
    }
}

impl From<abi::CatalogHit> for CatalogHit {
    fn from(hit: abi::CatalogHit) -> Self {
        let price_cents = hit.price_cents.or(free_price(hit.price_label.as_deref()));
        let member_price_cents = hit
            .member_price_cents
            .or(free_price(hit.member_price_label.as_deref()));
        let terms = OfferTerms {
            regular_price_cents: hit.regular_price_cents,
            regular_price_label: hit.regular_price_label,
            sale_ends_at: wire_time(hit.sale_ends_at.as_deref()),
            credit_price: hit.credit_price,
            credit_sale: hit.credit_sale.map(Into::into).unwrap_or_default(),
        }
        .checked(price_cents);
        Self {
            product_id: hit.product_id,
            title: hit.title,
            url: hit.url,
            cover_url: hit.cover_url,
            origin: hit.origin,
            subtitle: hit.subtitle,
            description: hit.description,
            publisher: hit.publisher,
            length_minutes: hit.length_minutes,
            published_at: hit.published_at,
            categories: genre_labels_text(&hit.genres),
            genres: bounded_genre_labels(&hit.genres),
            language: hit.language,
            price_cents,
            currency: hit.currency,
            price_label: hit.price_label,
            member_price_cents,
            member_price_label: hit.member_price_label,
            rating_overall: hit.rating_overall,
            rating_count: hit.rating_count,
            rating_performance: hit.rating_performance,
            rating_story: hit.rating_story,
            review_count: hit.review_count,
            is_abridged: abridgement_to_flag(hit.abridgement),
            is_explicit: explicitness_to_flag(hit.explicitness),
            work_kind: hit.work_kind,
            expression_kind: hit.expression_kind,
            media_kind: hit.media_kind,
            identifiers: hit.identifiers,
            credits: hit.credits,
            series_entries: cleaned_series(hit.series_entries),
            parent_product_id: hit.parent_product_id,
            rank_hint: hit.rank_hint.filter(|rank| *rank > 0),
            sample_url: hit.sample_url,
            terms,
        }
    }
}

/// A hit's series entries with each name cleaned the way the resolver
/// stores it ([`bookclerk_resolve::clean_series_name`]), so a search row
/// shows `King & Maxwell` for a store's `King & Maxwell Series`; an entry
/// whose name cleans to nothing is dropped.
fn cleaned_series(entries: Vec<abi::SeriesEntry>) -> Vec<abi::SeriesEntry> {
    entries
        .into_iter()
        .filter_map(|mut entry| {
            entry.name = bookclerk_resolve::clean_series_name(&entry.name);
            (!entry.name.is_empty()).then_some(entry)
        })
        .collect()
}

/// A guest's entity page as the wire `EntityListing` (each hit converted as a
/// catalog hit; a missing next page goes out as absent).
impl From<EntityPage> for abi::EntityListing {
    fn from(page: EntityPage) -> Self {
        Self {
            found: page.found,
            profile: page.profile,
            hits: page.hits.into_iter().map(Into::into).collect(),
            next_page: page.next_page.filter(|n| *n != 0),
            total: page.total,
        }
    }
}

impl From<SourcePurchaseHint> for abi::PurchaseHint {
    fn from(hint: SourcePurchaseHint) -> Self {
        Self {
            product_id: hint.product_id,
            title: hint.title,
            url: hint.url,
            price_cents: hint.price_cents,
            currency: hint.currency,
            price_label: hint.price_label,
            list_price_cents: hint.list_price_cents,
            list_price_label: hint.list_price_label,
            member_price_cents: hint.member_price_cents,
            member_price_label: hint.member_price_label,
            regular_price_cents: hint.terms.regular_price_cents,
            regular_price_label: hint.terms.regular_price_label,
            sale_ends_at: hint.terms.sale_ends_at.map(|at| at.to_rfc3339()),
            credit_price: hint.terms.credit_price,
            credit_sale: known_credit_sale(hint.terms.credit_sale),
        }
    }
}

impl From<abi::PurchaseHint> for SourcePurchaseHint {
    fn from(hint: abi::PurchaseHint) -> Self {
        let cents = |cents: Option<i64>, label: Option<&String>| {
            cents.or(free_price(label.map(String::as_str)))
        };
        let price_cents = cents(hint.price_cents, hint.price_label.as_ref());
        let list_price_cents = cents(hint.list_price_cents, hint.list_price_label.as_ref());
        let member_price_cents = cents(hint.member_price_cents, hint.member_price_label.as_ref());
        let terms = OfferTerms {
            regular_price_cents: hint.regular_price_cents,
            regular_price_label: hint.regular_price_label,
            sale_ends_at: wire_time(hint.sale_ends_at.as_deref()),
            credit_price: hint.credit_price,
            credit_sale: hint.credit_sale.map(Into::into).unwrap_or_default(),
        }
        .checked(list_price_cents.or(price_cents));
        Self {
            product_id: hint.product_id,
            title: hint.title,
            url: hint.url,
            price_cents,
            currency: hint.currency,
            price_label: hint.price_label,
            list_price_cents,
            list_price_label: hint.list_price_label,
            member_price_cents,
            member_price_label: hint.member_price_label,
            terms,
        }
    }
}

impl From<abi::PurchaseHintResult> for PricedAnswer {
    /// A guest's answer: the hint when `found`, plus its title-search records
    /// and whether the lookup was finished.
    fn from(result: abi::PurchaseHintResult) -> Self {
        Self {
            hint: result.found.then(|| SourcePurchaseHint::from(result.hint)),
            records: result
                .records
                .into_iter()
                .map(|priced| PricedListing {
                    record: CatalogHit::from(priced.record),
                    hint: SourcePurchaseHint::from(priced.hint),
                })
                .collect(),
            incomplete: result.incomplete,
        }
    }
}

impl From<PricedAnswer> for abi::PurchaseHintResult {
    /// A guest's answer as it goes over the wire: `found` when the store
    /// picked a hint, plus every priced title-search record and
    /// whether the lookup was finished.
    fn from(answer: PricedAnswer) -> Self {
        Self {
            found: answer.hint.is_some(),
            hint: answer.hint.map(abi::PurchaseHint::from).unwrap_or_default(),
            records: answer
                .records
                .into_iter()
                .map(|priced| abi::PricedRecord {
                    record: abi::CatalogHit::from(priced.record),
                    hint: abi::PurchaseHint::from(priced.hint),
                })
                .collect(),
            incomplete: answer.incomplete,
        }
    }
}

impl From<CatalogSearchSort> for abi::CatalogSort {
    /// Host-only re-rank modes (`price`, `length`) have no upstream sort; they
    /// travel as `relevance` and the host re-ranks the merged result.
    fn from(sort: CatalogSearchSort) -> Self {
        match sort {
            CatalogSearchSort::Relevance | CatalogSearchSort::Price | CatalogSearchSort::Length => {
                Self::Relevance
            }
            CatalogSearchSort::Popularity => Self::Popularity,
            CatalogSearchSort::Rating => Self::Rating,
            CatalogSearchSort::Title => Self::Title,
            CatalogSearchSort::Author => Self::Author,
        }
    }
}

impl From<abi::CatalogSort> for CatalogSearchSort {
    fn from(sort: abi::CatalogSort) -> Self {
        match sort {
            abi::CatalogSort::Relevance => Self::Relevance,
            abi::CatalogSort::Popularity => Self::Popularity,
            abi::CatalogSort::Rating => Self::Rating,
            abi::CatalogSort::Title => Self::Title,
            abi::CatalogSort::Author => Self::Author,
        }
    }
}

/// Wire facet for an optional host search field (`None` → `any`).
#[must_use]
pub fn catalog_field_to_abi(field: Option<CatalogSearchField>) -> abi::CatalogField {
    match field {
        None => abi::CatalogField::Any,
        Some(CatalogSearchField::Author) => abi::CatalogField::Author,
        Some(CatalogSearchField::Narrator) => abi::CatalogField::Narrator,
        Some(CatalogSearchField::Series) => abi::CatalogField::Series,
        Some(CatalogSearchField::Genre) => abi::CatalogField::Genre,
    }
}

/// Host search field for a wire facet (`any` → `None`).
#[must_use]
pub fn catalog_field_from_abi(field: abi::CatalogField) -> Option<CatalogSearchField> {
    match field {
        abi::CatalogField::Any => None,
        abi::CatalogField::Author => Some(CatalogSearchField::Author),
        abi::CatalogField::Narrator => Some(CatalogSearchField::Narrator),
        abi::CatalogField::Series => Some(CatalogSearchField::Series),
        abi::CatalogField::Genre => Some(CatalogSearchField::Genre),
    }
}

impl From<&CatalogSearchOpts> for abi::SearchCatalogParams {
    fn from(opts: &CatalogSearchOpts) -> Self {
        Self {
            query: opts.query.clone(),
            region: opts.region.clone(),
            limit: count_u32(opts.limit),
            page: opts.page.max(1),
            sort: opts.sort.into(),
            field: catalog_field_to_abi(opts.field),
            language: opts.language.clone(),
        }
    }
}

impl From<abi::SearchCatalogParams> for CatalogSearchOpts {
    fn from(params: abi::SearchCatalogParams) -> Self {
        Self {
            query: params.query,
            region: params.region,
            limit: count_usize(params.limit),
            page: params.page.max(1),
            sort: params.sort.into(),
            field: catalog_field_from_abi(params.field),
            language: params.language,
        }
    }
}

/// Builds `expandCandidates` params from a seed plus the result cap.
#[must_use]
pub fn expand_candidates_params(seed: &ExpandSeed, limit: usize) -> abi::ExpandCandidatesParams {
    abi::ExpandCandidatesParams {
        source: seed.source.clone(),
        product_id: seed.product_id.clone(),
        title: seed.title.clone(),
        authors: seed.authors.clone(),
        narrators: seed.narrators.clone(),
        series: seed.series.clone(),
        series_asin: seed.series_asin.clone(),
        asin: seed.asin.clone(),
        isbn: seed.isbn.clone(),
        region: seed.region.clone(),
        limit: count_u32(limit),
    }
}

/// Splits `expandCandidates` params into the host seed and result cap.
#[must_use]
pub fn expand_seed_from_params(params: abi::ExpandCandidatesParams) -> (ExpandSeed, usize) {
    let limit = count_usize(params.limit);
    (
        ExpandSeed {
            source: params.source,
            product_id: params.product_id,
            title: params.title,
            authors: params.authors,
            narrators: params.narrators,
            series: params.series,
            series_asin: params.series_asin,
            asin: params.asin,
            isbn: params.isbn,
            region: params.region,
        },
        limit,
    )
}

impl From<&PurchaseHintOpts> for abi::PurchaseHintParams {
    fn from(opts: &PurchaseHintOpts) -> Self {
        Self {
            product_id: opts.product_id.clone(),
            title: opts.title.clone(),
            authors: opts.authors.clone(),
            asin: opts.asin.clone(),
            isbn: opts.isbn.clone(),
            region: opts.region.clone(),
            with_price: opts.with_price,
            lookup: opts.lookup,
        }
    }
}

impl From<abi::PurchaseHintParams> for PurchaseHintOpts {
    fn from(params: abi::PurchaseHintParams) -> Self {
        Self {
            product_id: params.product_id,
            title: params.title,
            authors: params.authors,
            asin: params.asin,
            isbn: params.isbn,
            region: params.region,
            with_price: params.with_price,
            lookup: params.lookup,
        }
    }
}

/// Builds guest login params. `plugin_data_dir` is the jail-granted data
/// directory; `opts.sign_in` becomes the browser sign-in offer. The old
/// callback fields stay empty.
#[must_use]
pub fn login_params(plugin_data_dir: String, opts: LoginOptions) -> abi::LoginParams {
    abi::LoginParams {
        plugin_data_dir,
        marketplace: opts.marketplace,
        label: opts.label,
        email: opts.email,
        password: opts.password,
        force: opts.force,
        callback_bind: None,
        callback_ipc: None,
        callback_public_base: None,
        external: opts.external,
        response_url: opts.response_url,
        show_qr: opts.show_qr,
        timeout_secs: opts.timeout_secs,
        extra: abi::ExtensibleConfig::json(&opts.extra),
        sign_in: opts
            .sign_in
            .map(|route| abi::SignInOffer {
                path: route.path,
                origin: route.origin,
            })
            .unwrap_or_default(),
    }
}

impl From<abi::LoginParams> for LoginOptions {
    /// Guest view of host login params; an empty sign-in path means the host
    /// offered none.
    fn from(params: abi::LoginParams) -> Self {
        Self {
            marketplace: params.marketplace,
            label: params.label,
            email: params.email,
            password: params.password,
            force: params.force,
            sign_in: (!params.sign_in.path.is_empty()).then_some(crate::types::SignInRoute {
                path: params.sign_in.path,
                origin: params.sign_in.origin,
            }),
            external: params.external,
            response_url: params.response_url,
            show_qr: params.show_qr,
            timeout_secs: params.timeout_secs,
            extra: params.extra.json_value().unwrap_or(serde_json::Value::Null),
        }
    }
}

/// RFC 3339 wire timestamp as UTC; `None` when it does not parse.
#[must_use]
pub fn parse_rfc3339(raw: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    chrono::DateTime::parse_from_rfc3339(raw.trim())
        .ok()
        .map(|dt| dt.with_timezone(&chrono::Utc))
}

/// RFC 3339 wire form of a host timestamp, for `ScanBook` date fields.
///
/// Sub-second precision is kept when the timestamp has it, so a round
/// trip through the wire form returns the same instant.
#[must_use]
pub fn rfc3339(at: chrono::DateTime<chrono::Utc>) -> String {
    at.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true)
}

/// Store page a numbered store cursor names: page 1 for the empty store
/// cursor that starts a pass, otherwise the page [`store_page_cursor`] wrote.
///
/// Storefronts with numbered library pages hand this to the SDK's
/// `scan_page` helper as their own store cursor; the helper wraps it in the
/// scan cursor the host sees.
///
/// # Errors
///
/// Returns an `invalid_cursor` [`abi::PluginError`] when the store cursor is
/// not one [`store_page_cursor`] wrote (a page below 2 included), so the
/// host restarts the pass.
pub fn store_page_from_cursor(store_cursor: &str) -> Result<u32, abi::PluginError> {
    if store_cursor.is_empty() {
        return Ok(1);
    }
    Some(store_cursor)
        .filter(|digits| !digits.starts_with('0') && digits.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|digits| digits.parse::<u32>().ok())
        .filter(|page| *page >= 2)
        .ok_or_else(|| abi::PluginError::invalid_cursor("not a store page this plugin wrote"))
}

/// Store cursor naming the store page after this one, read back by
/// [`store_page_from_cursor`]; empty when `next` is `None` (the last page).
#[must_use]
pub fn store_page_cursor(next: Option<u32>) -> String {
    next.map(|page| page.to_string()).unwrap_or_default()
}

/// The pass's credential document, checked against the account it scans.
///
/// # Errors
///
/// Returns [`crate::SourceError::Auth`] when the host sent no credential,
/// a credential for another account, or a blob that is not JSON.
pub fn scan_credential(params: &abi::ScanParams) -> crate::Result<serde_json::Value> {
    if params.account_id.is_empty() || params.credential.account_id != params.account_id {
        return Err(crate::SourceError::Auth(format!(
            "no credentials for account `{}` from host; run login first",
            params.account_id
        )));
    }
    credentials_from_bytes(&params.credential.credentials)
}

/// Encodes a credential document as the opaque bytes the ABI carries.
///
/// # Errors
///
/// Returns when `credentials` cannot be serialized.
pub fn credentials_to_bytes(credentials: &serde_json::Value) -> crate::Result<Vec<u8>> {
    serde_json::to_vec(credentials).map_err(|err| crate::SourceError::api(err.to_string()))
}

/// Decodes an opaque credential blob into the JSON document guests store.
///
/// # Errors
///
/// Returns [`crate::SourceError::Auth`] when the bytes are not JSON.
pub fn credentials_from_bytes(bytes: &[u8]) -> crate::Result<serde_json::Value> {
    serde_json::from_slice(bytes)
        .map_err(|err| crate::SourceError::Auth(format!("invalid credential blob: {err}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The host's sign-in offer reaches the guest and back, and no offer
    /// travels as an empty path that the guest reads as none.
    #[test]
    fn login_params_carry_the_sign_in_offer() {
        let route = crate::types::SignInRoute {
            path: "/api/portal/sign-in/abc".into(),
            origin: Some("https://lib.example".into()),
        };
        let params = login_params(
            "/data".into(),
            LoginOptions {
                sign_in: Some(route.clone()),
                ..LoginOptions::default()
            },
        );
        assert_eq!(params.sign_in.path, route.path);
        assert_eq!(params.callback_bind, None);
        assert_eq!(LoginOptions::from(params).sign_in, Some(route));
        let none = login_params("/data".into(), LoginOptions::default());
        assert!(none.sign_in.path.is_empty());
        assert_eq!(LoginOptions::from(none).sign_in, None);
    }

    #[test]
    fn source_account_roundtrips_through_wire() {
        let account = SourceAccount {
            account_id: "acct-1".into(),
            source: "libro".into(),
            marketplace: "us".into(),
            label: Some("Main".into()),
            scan_enabled: true,
        };
        let back = SourceAccount::from(abi::SourceAccount::from(account.clone()));
        assert_eq!(format!("{back:?}"), format!("{account:?}"));
    }

    #[test]
    fn purchase_hint_roundtrips_and_decodes_entities() {
        let hint = SourcePurchaseHint {
            product_id: "p-9".into(),
            title: Some("Tom &amp; Jerry".into()),
            url: Some("https://example.test/p-9".into()),
            price_cents: Some(1499),
            currency: Some("USD".into()),
            price_label: Some("&#36;14.99".into()),
            list_price_cents: Some(1999),
            list_price_label: Some("&#36;19.99".into()),
            member_price_cents: Some(999),
            member_price_label: Some("&#36;9.99".into()),
            terms: OfferTerms {
                regular_price_cents: Some(2999),
                regular_price_label: Some("&#36;29.99".into()),
                sale_ends_at: DateTime::from_timestamp(1_800_000_000, 0),
                credit_price: Some(1),
                credit_sale: CreditSale::Accepted,
            },
        };
        let back = SourcePurchaseHint::from(abi::PurchaseHint::from(hint.clone()));
        assert_eq!(format!("{back:?}"), format!("{hint:?}"));

        let decoded = back.decode_html_entities();
        assert_eq!(decoded.title.as_deref(), Some("Tom & Jerry"));
        assert_eq!(decoded.price_label.as_deref(), Some("$14.99"));
        assert_eq!(decoded.list_price_label.as_deref(), Some("$19.99"));
        assert_eq!(decoded.member_price_label.as_deref(), Some("$9.99"));
        let regular = decoded.terms.regular_price_label.as_deref();
        assert_eq!(regular, Some("$29.99"));
    }

    #[test]
    fn credit_sales_round_trip_through_the_wire() {
        for sale in [
            CreditSale::Unknown,
            CreditSale::Accepted,
            CreditSale::Refused,
        ] {
            assert_eq!(CreditSale::from(abi::CreditSale::from(sale)), sale);
        }
        assert_eq!(known_credit_sale(CreditSale::Unknown), None);
    }

    /// What a guest says about a sale is checked against the price it goes
    /// with, which a free title states only in its label.
    #[test]
    fn offer_terms_are_checked_at_the_boundary() {
        let hint = |price_cents: Option<i64>, label: &str| {
            SourcePurchaseHint::from(abi::PurchaseHint {
                product_id: "p-1".into(),
                price_cents,
                price_label: Some(label.into()),
                regular_price_cents: Some(1199),
                sale_ends_at: Some("2027-01-02T23:59:59Z".into()),
                credit_sale: Some(abi::CreditSale::Refused),
                credit_price: Some(3),
                ..Default::default()
            })
            .terms
        };
        let free = hint(None, "FREE");
        assert_eq!(free.regular_price_cents, Some(1199));
        assert!(free.sale_ends_at.is_some());
        assert_eq!(free.credit_sale, CreditSale::Refused);
        assert_eq!(free.credit_price, None, "a refusal has no price");
        let dearer = hint(Some(1500), "$15.00");
        assert_eq!(dearer.regular_price_cents, None);
        assert_eq!(dearer.sale_ends_at, None);
        assert_eq!(hint(None, "soon").regular_price_cents, None);

        let odd = CatalogHit::from(abi::CatalogHit {
            price_cents: Some(100),
            regular_price_cents: Some(200),
            sale_ends_at: Some("next week".into()),
            ..Default::default()
        });
        assert_eq!(odd.terms.regular_price_cents, Some(200));
        assert_eq!(odd.terms.sale_ends_at, None);
    }

    #[test]
    fn purchase_hint_result_keeps_title_records() {
        let priced = |id: &str, label: &str| abi::PricedRecord {
            record: abi::CatalogHit {
                product_id: id.into(),
                title: "Tom &amp; Jerry".into(),
                ..Default::default()
            },
            hint: abi::PurchaseHint {
                product_id: id.into(),
                price_label: Some(label.into()),
                ..Default::default()
            },
        };
        let answer = PricedAnswer::from(abi::PurchaseHintResult {
            found: true,
            hint: abi::PurchaseHint {
                product_id: "narrated".into(),
                ..Default::default()
            },
            records: vec![priced("narrated", "&#36;10"), priced("cast", "$20")],
            incomplete: false,
        })
        .decode_html_entities();
        assert_eq!(
            answer.hint.map(|hint| hint.product_id).as_deref(),
            Some("narrated")
        );
        let records: Vec<(String, String, Option<String>)> = answer
            .records
            .into_iter()
            .map(|p| (p.record.product_id, p.record.title, p.hint.price_label))
            .collect();
        assert_eq!(
            records,
            vec![
                (
                    "narrated".to_string(),
                    "Tom & Jerry".to_string(),
                    Some("$10".to_string())
                ),
                (
                    "cast".to_string(),
                    "Tom & Jerry".to_string(),
                    Some("$20".to_string())
                ),
            ]
        );

        let missing = PricedAnswer::from(abi::PurchaseHintResult::default());
        assert!(missing.hint.is_none());
        assert!(missing.records.is_empty());
        assert!(!missing.incomplete, "not sold, and that is the answer");
        let untried = PricedAnswer::from(abi::PurchaseHintResult {
            incomplete: true,
            ..Default::default()
        });
        assert!(untried.decode_html_entities().incomplete);
    }

    /// A guest's answer survives the trip to the wire and back: the pick,
    /// `found`, and every record with its price.
    #[test]
    fn priced_answers_round_trip_through_the_wire_result() {
        let listing = |id: &str, cents: i64| PricedListing {
            record: CatalogHit {
                product_id: id.into(),
                title: "The Sunlit Man".into(),
                ..Default::default()
            },
            hint: SourcePurchaseHint {
                product_id: id.into(),
                price_cents: Some(cents),
                ..Default::default()
            },
        };
        let answer = PricedAnswer {
            hint: Some(listing("narrated", 1000).hint),
            records: vec![listing("narrated", 1000), listing("cast", 2000)],
            incomplete: true,
        };
        let wire = abi::PurchaseHintResult::from(answer);
        assert!(wire.found);
        assert_eq!(wire.records.len(), 2);
        let back = PricedAnswer::from(wire);
        assert!(back.incomplete);
        assert_eq!(
            back.hint.map(|h| (h.product_id, h.price_cents)),
            Some(("narrated".to_string(), Some(1000)))
        );
        let records: Vec<(String, Option<i64>)> = back
            .records
            .into_iter()
            .map(|p| (p.record.product_id, p.hint.price_cents))
            .collect();
        assert_eq!(
            records,
            vec![
                ("narrated".to_string(), Some(1000)),
                ("cast".to_string(), Some(2000))
            ]
        );

        let nothing = abi::PurchaseHintResult::from(PricedAnswer::default());
        assert!(!nothing.found);
        assert!(nothing.records.is_empty());
    }

    #[test]
    fn catalog_sort_and_field_map_both_ways() {
        for sort in [
            abi::CatalogSort::Relevance,
            abi::CatalogSort::Popularity,
            abi::CatalogSort::Rating,
            abi::CatalogSort::Title,
            abi::CatalogSort::Author,
        ] {
            assert_eq!(abi::CatalogSort::from(CatalogSearchSort::from(sort)), sort);
        }
        for field in [
            abi::CatalogField::Any,
            abi::CatalogField::Author,
            abi::CatalogField::Narrator,
            abi::CatalogField::Series,
            abi::CatalogField::Genre,
        ] {
            assert_eq!(catalog_field_to_abi(catalog_field_from_abi(field)), field);
        }
    }

    #[test]
    fn expand_params_roundtrip_seed_and_limit() {
        let seed = ExpandSeed {
            source: "chirp".into(),
            product_id: "42".into(),
            title: "Dune".into(),
            authors: Some("Frank Herbert".into()),
            narrators: Some("Scott Brick".into()),
            series: Some("Dune".into()),
            series_asin: Some("B000".into()),
            asin: Some("B001".into()),
            isbn: Some("9780000000000".into()),
            region: "us".into(),
        };
        let (back, limit) = expand_seed_from_params(expand_candidates_params(&seed, 7));
        assert_eq!(limit, 7);
        assert_eq!(format!("{back:?}"), format!("{seed:?}"));
    }

    #[test]
    fn purchase_hint_params_roundtrip() {
        let opts = PurchaseHintOpts {
            product_id: Some("p-1".into()),
            title: Some("Dune".into()),
            authors: Some("Frank Herbert".into()),
            asin: Some("B001".into()),
            isbn: Some("9780000000000".into()),
            region: "uk".into(),
            with_price: true,
            lookup: abi::PriceLookup::Isbn,
        };
        let back = PurchaseHintOpts::from(abi::PurchaseHintParams::from(&opts));
        assert_eq!(format!("{back:?}"), format!("{opts:?}"));
    }

    /// Converts `plain` to the wire with empty bodies, remembering each key's path.
    fn to_wire(plain: PlainFetch) -> (abi::PlainFetch, std::collections::HashMap<String, PathBuf>) {
        let mut paths = std::collections::HashMap::new();
        let wire = into_wire_fetch::<()>(plain, |key, role, path| {
            paths.insert(key.to_string(), path.to_path_buf());
            Ok(abi::FetchedStream {
                key: key.to_string(),
                role,
                ..abi::FetchedStream::default()
            })
        })
        .unwrap();
        (wire, paths)
    }

    #[test]
    fn plain_fetch_roundtrips_through_wire() {
        let plain = PlainFetch {
            parts: vec![PlainAudioPart {
                path: PathBuf::from("/tmp/a.m4a"),
                title: Some("Part 1".into()),
                duration_ms: Some(1234),
            }],
            m4b_path: None,
            cover_path: Some(PathBuf::from("/tmp/cover.jpg")),
            chapters: vec![("Ch 1".into(), 0), ("Ch 2".into(), 5000)],
            chapter_kind: abi::ChapterKind::Tracks,
            companion_pdf: Some(FetchedPdf::File("/tmp/book.pdf".into())),
            store_records: Default::default(),
            timeline_cut: Some(TimelineCut {
                lead_in_ms: 4_025,
                tail_ms: 5_000,
            }),
        };
        let (wire, paths) = to_wire(plain.clone());
        assert_eq!(wire.files[0].key, "part-0001");
        assert_eq!(wire.files[1].key, "cover");
        assert_eq!(wire.files[0].content_type.as_deref(), Some("audio/mp4"));
        assert_eq!(wire.files[1].content_type.as_deref(), Some("image/jpeg"));
        assert_eq!(wire.files[2].key, "companion-pdf");
        assert_eq!(
            wire.files[2].content_type.as_deref(),
            Some("application/pdf")
        );
        assert_eq!(wire.chapters[1].start_ms, 5000);
        assert_eq!(wire.media_kind, abi::MediaKind::Audio);
        let media = abi::MediaSupport {
            work_kinds: vec![abi::WorkKind::Book],
            lists: vec![abi::MediaKind::Audio],
            fetches: vec![abi::MediaKind::Audio],
        };
        assert_eq!(abi::validate_plain_fetch(&wire, &media), Ok(()));
        let back = PlainFetch::from_drained(wire, |f| paths[&f.key].clone(), None).unwrap();
        assert_eq!(back.chapters, plain.chapters);
        assert_eq!(back.chapter_kind, abi::ChapterKind::Tracks);
        assert_eq!(back.m4b_path, None);
        assert_eq!(back.cover_path, plain.cover_path);
        assert_eq!(back.parts[0].path, plain.parts[0].path);
        assert_eq!(back.parts[0].title, plain.parts[0].title);
        assert_eq!(back.companion_pdf, plain.companion_pdf);
        assert_eq!(back.timeline_cut, plain.timeline_cut);
    }

    /// A PDF the guest could not download travels as a body that fails with
    /// the reason, and the host maps its drain's failure, never a path. The
    /// retired `pdfUrl` reaches nothing.
    #[tokio::test]
    async fn a_failed_companion_pdf_keeps_its_reason() {
        let plain = |pdf| PlainFetch {
            parts: Vec::new(),
            m4b_path: Some("/tmp/a.m4b".into()),
            cover_path: None,
            chapters: Vec::new(),
            chapter_kind: abi::ChapterKind::Unknown,
            companion_pdf: Some(pdf),
            store_records: StoreRecords::default(),
            timeline_cut: None,
        };
        let wait = std::time::Duration::from_secs(7);
        for (pdf, code, retry) in [
            (
                FetchedPdf::Failed("HTTP 403".into()),
                abi::PluginErrorCode::Unavailable,
                None,
            ),
            (
                FetchedPdf::RateLimited(Some(wait)),
                abi::PluginErrorCode::RateLimited,
                Some(wait),
            ),
        ] {
            let (mut wire, paths) = to_wire(plain(pdf.clone()));
            wire.pdf_url = Some("http://127.0.0.1:1/admin".into());
            let body = std::mem::take(&mut wire.files[1].body);
            let Err(err) = body.open().await else {
                panic!("the body has nothing to read");
            };
            assert_eq!(err.code, code);
            assert_eq!(err.retry_after(), retry);
            let back = PlainFetch::from_drained(
                wire,
                |f| paths.get(&f.key).cloned().unwrap_or_default(),
                Some(pdf.clone()),
            )
            .unwrap();
            assert_eq!(back.companion_pdf, Some(pdf));
        }
        let (mut wire, paths) = to_wire(PlainFetch {
            companion_pdf: None,
            ..plain(FetchedPdf::Failed(String::new()))
        });
        wire.pdf_url = Some("http://127.0.0.1:1/admin".into());
        let back = PlainFetch::from_drained(wire, |f| paths[&f.key].clone(), None).unwrap();
        assert_eq!(back.companion_pdf, None);
    }

    /// A cut longer than any brand audio is not trusted.
    #[test]
    fn a_reported_cut_is_kept_only_within_bounds() {
        let cut = TimelineCut::bounded(crate::types::MAX_TIMELINE_CUT_MS, u64::MAX);
        assert_eq!(cut.lead_in_ms, crate::types::MAX_TIMELINE_CUT_MS);
        assert_eq!(cut.tail_ms, 0);
        assert!(!cut.is_empty());
        assert!(TimelineCut::bounded(u64::MAX, 0).is_empty());
    }

    #[test]
    fn every_known_extension_names_a_media_type() {
        for (name, mime) in [
            ("a.MP3", Some("audio/mpeg")),
            ("a.m4b", Some("audio/mp4")),
            ("a.aac", Some("audio/aac")),
            ("a.flac", Some("audio/flac")),
            ("a.oga", Some("audio/ogg")),
            ("a.opus", Some("audio/opus")),
            ("a.wav", Some("audio/wav")),
            ("a.wma", Some("audio/x-ms-wma")),
            ("c.jpeg", Some("image/jpeg")),
            ("c.png", Some("image/png")),
            ("c.webp", Some("image/webp")),
            ("a.bin", None),
            ("noext", None),
        ] {
            assert_eq!(content_type_of(Path::new(name)).as_deref(), mime, "{name}");
        }
    }

    #[test]
    fn an_assembled_m4b_is_the_whole_edition() {
        let plain = PlainFetch {
            parts: vec![PlainAudioPart {
                path: PathBuf::from("/tmp/a.m4a"),
                title: None,
                duration_ms: None,
            }],
            m4b_path: Some(PathBuf::from("/tmp/book.m4b")),
            cover_path: None,
            chapters: Vec::new(),
            chapter_kind: abi::ChapterKind::Unknown,
            companion_pdf: None,
            store_records: Default::default(),
            timeline_cut: Default::default(),
        };
        let (wire, paths) = to_wire(plain);
        assert_eq!(wire.files.len(), 1);
        assert_eq!(wire.files[0].role, abi::FetchedFileRole::Whole);
        assert_eq!(wire.files[0].key, WHOLE_KEY);
        let back = PlainFetch::from_drained(wire, |f| paths[&f.key].clone(), None).unwrap();
        assert_eq!(back.m4b_path, Some(PathBuf::from("/tmp/book.m4b")));
        assert!(back.parts.is_empty());
    }

    #[test]
    fn only_audio_fetches_reach_the_host() {
        let wire = abi::PlainFetch {
            media_kind: abi::MediaKind::Ebook,
            ..abi::PlainFetch::default()
        };
        assert_eq!(
            PlainFetch::from_drained(wire, |_| PathBuf::new(), None).unwrap_err(),
            FetchConversionError::CarrierNotAcquired(abi::MediaKind::Ebook)
        );
    }

    #[test]
    fn abridgement_is_tri_state() {
        for flag in [None, Some(true), Some(false)] {
            assert_eq!(abridgement_to_flag(abridgement_from_flag(flag)), flag);
        }
        let hit = CatalogHit {
            product_id: "p".into(),
            title: "T".into(),
            is_abridged: Some(false),
            ..CatalogHit::default()
        };
        let wire: abi::CatalogHit = hit.into();
        assert_eq!(wire.abridgement, abi::Abridgement::Unabridged);
    }

    #[test]
    fn search_params_map_host_only_sorts_to_relevance() {
        let opts = CatalogSearchOpts {
            query: "dune".into(),
            sort: CatalogSearchSort::Price,
            field: Some(CatalogSearchField::Narrator),
            limit: 25,
            page: 0,
            ..CatalogSearchOpts::default()
        };
        let params = abi::SearchCatalogParams::from(&opts);
        assert_eq!(params.sort, abi::CatalogSort::Relevance);
        assert_eq!(params.field, abi::CatalogField::Narrator);
        assert_eq!(params.page, 1);
        let back = CatalogSearchOpts::from(params);
        assert_eq!(back.limit, 25);
        assert_eq!(back.field, Some(CatalogSearchField::Narrator));
    }

    #[test]
    fn store_page_cursors_round_trip_and_refuse_foreign_text() {
        assert_eq!(store_page_from_cursor(""), Ok(1));
        assert_eq!(store_page_cursor(None), "");
        for page in [2, 3, 1000, u32::MAX] {
            assert_eq!(
                store_page_from_cursor(&store_page_cursor(Some(page))),
                Ok(page)
            );
        }
        for bad in ["1", "0", "02", "x", "page:2", "-3", "+3", "4294967296"] {
            let err = store_page_from_cursor(bad).expect_err(bad);
            assert_eq!(err.code, abi::PluginErrorCode::InvalidCursor, "{bad}");
        }
    }

    #[test]
    fn scan_credential_must_name_the_pass_account() {
        let mut params = abi::ScanParams {
            account_id: "a".into(),
            credential: abi::AccountCredential {
                account_id: "a".into(),
                credentials: br#"{"token":"t"}"#.to_vec(),
                refresh_kept_elsewhere: false,
            },
            ..abi::ScanParams::default()
        };
        assert_eq!(scan_credential(&params).expect("credential")["token"], "t");
        params.credential.account_id = "b".into();
        assert!(scan_credential(&params).is_err());
        params.account_id = String::new();
        params.credential.account_id = String::new();
        assert!(scan_credential(&params).is_err());
    }

    #[test]
    fn rfc3339_keeps_sub_second_precision() {
        let at = parse_rfc3339("2023-01-01T12:34:56.789Z").expect("valid timestamp");
        assert_eq!(rfc3339(at), "2023-01-01T12:34:56.789Z");
        let whole = parse_rfc3339("2023-01-01T12:34:56Z").expect("valid timestamp");
        assert_eq!(rfc3339(whole), "2023-01-01T12:34:56Z");
    }

    #[test]
    fn catalog_hit_round_trips_structured_records() {
        use crate::records::{self, CreditRole, IdentifierScheme, MediaKind};
        let hit = CatalogHit {
            product_id: "p".into(),
            title: "T".into(),
            credits: records::credits_from_names(["A"], CreditRole::Author),
            identifiers: records::identifier(IdentifierScheme::Isbn, "978", None)
                .into_iter()
                .collect(),
            series_entries: records::series_entries(Some("S"), Some("1")),
            media_kind: MediaKind::Ebook,
            parent_product_id: Some("show".into()),
            sample_url: Some("https://samples.example/p.mp3".into()),
            ..CatalogHit::default()
        };
        let back = CatalogHit::from(abi::CatalogHit::from(hit.clone()));
        assert_eq!(back.sample_url, hit.sample_url);
        assert_eq!(back.authors().as_deref(), Some("A"));
        assert_eq!(back.narrators(), None);
        assert_eq!(back.isbn().as_deref(), Some("978"));
        assert_eq!(back.asin(), None);
        assert_eq!(back.series().as_deref(), Some("S"));
        assert_eq!(back.series_index().as_deref(), Some("1"));
        assert_eq!(back.media_kind, MediaKind::Ebook);
        assert_eq!(back.parent_product_id, hit.parent_product_id);
    }

    #[test]
    fn login_params_wrap_extra_as_json_config() {
        let opts = LoginOptions {
            marketplace: "uk".into(),
            extra: serde_json::json!({ "ascii_qr": true }),
            ..LoginOptions::default()
        };
        let params = login_params("/tmp/data".into(), opts);
        assert_eq!(params.extra.media_type, abi::JSON_MEDIA_TYPE);
        let back = LoginOptions::from(params);
        assert_eq!(back.marketplace, "uk");
        assert_eq!(back.extra["ascii_qr"], true);
    }

    #[test]
    fn credentials_roundtrip_as_json() {
        let bytes = credentials_to_bytes(&serde_json::json!({ "token": "t" })).unwrap();
        assert_eq!(credentials_from_bytes(&bytes).unwrap()["token"], "t");
        credentials_from_bytes(b"not json").expect_err("must reject non-JSON blobs");
    }
}
