//! Sans-IO checks for the `LIBRARY` and `DISCOVER` bindings.
//!
//! A plugin looks up books, downloads and holdings through [`crate::Library`]
//! and the stores and a patron's shelves through [`crate::Discover`]. As with
//! [`crate::activity`], the guest SDK applies these checks before a call
//! leaves and the host again before one reaches the library, and the fuzz
//! target drives the same code.
//!
//! Whether the operator approved the scope a call needs, whether a patron
//! exists and what they may see are the host's checks: only it knows.

use crate::activity::{
    check_book, check_cursor, is_id, limit as length, page_limit, parse_patron_id, sent, BookName,
};
use crate::generated::{
    BookLookup, BookMatches, BookPage, BookSearch, DownloadAsk, DownloadFilter, DownloadPage,
    DownloadQuery, DownloadState, FingerprintBytes, FingerprintPage, FingerprintQuery,
    FingerprintRead, HoldingPage, HoldingQuery, ListingPage, ListingQuery, MatchQuery, NamePage,
    NameQuery, ShelfQuery, StoreBookPage, StoreSearch,
};
use crate::limits::{
    MAX_FINGERPRINT_FILES, MAX_FINGERPRINT_READ_BYTES, MAX_MATCH_BOOKS, MAX_MATCH_TEXT_BYTES,
    MAX_OFFER_BOOKS, MAX_SEARCH_TEXT_BYTES, MAX_STORE_BOOK_PAGE,
};
use crate::{PluginError, Result};

/// The part of the library or of Discover a call is about. Each has its own
/// consent scopes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum LibraryArea {
    /// The books the library knows, and their series and people.
    Books,
    /// Downloads.
    Downloads,
    /// Who has a book.
    Holdings,
    /// What the stored audio sounds like.
    Fingerprints,
    /// What the stores say about the editions held.
    Listings,
    /// Books in the stores.
    Search,
    /// What the library recommends to a patron.
    Shelves,
    /// How books go with a patron's taste.
    Matches,
}

impl LibraryArea {
    /// The areas of `env.LIBRARY`.
    pub const LIBRARY: [Self; 5] = [
        Self::Books,
        Self::Downloads,
        Self::Holdings,
        Self::Fingerprints,
        Self::Listings,
    ];

    /// The areas of `env.DISCOVER`.
    pub const DISCOVER: [Self; 3] = [Self::Search, Self::Shelves, Self::Matches];

    /// The area's scope without its access, such as `library.books`: also its
    /// row under `[bindings]`, and in upper case its place on `env`.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Books => "library.books",
            Self::Downloads => "library.downloads",
            Self::Holdings => "library.holdings",
            Self::Fingerprints => "library.fingerprints",
            Self::Listings => "library.listings",
            Self::Search => "discover.search",
            Self::Shelves => "discover.shelves",
            Self::Matches => "discover.matches",
        }
    }

    /// The scope that covers looking the area up.
    #[must_use]
    pub fn read_scope(self) -> String {
        format!("{}:read", self.key())
    }
}

/// The scope that covers asking for a download.
pub const DOWNLOAD_WRITE_SCOPE: &str = "library.downloads:write";

/// The scope that adds who has a book.
pub const HOLDING_IDENTITY_SCOPE: &str = "library.holdings.identity:read";

/// One page of a lookup whose fields are well formed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckedPage<'a> {
    /// Where the page before ended.
    pub cursor: Option<&'a str>,
    /// Most entries to answer, at least 1.
    pub limit: u32,
}

/// Checks a cursor and a limit.
///
/// # Errors
///
/// `invalid_cursor` for a malformed cursor, `invalid_params` for a limit
/// over the most a page holds.
fn check_page(cursor: Option<&String>, limit: Option<u32>) -> Result<CheckedPage<'_>> {
    check_cursor(cursor)?;
    Ok(CheckedPage {
        cursor: sent(cursor),
        limit: page_limit(limit)?,
    })
}

/// Checks a cursor and a limit of a page of store books.
///
/// # Errors
///
/// `invalid_cursor` for a malformed cursor, `invalid_params` for a limit
/// over the most a page holds.
fn check_store_page(cursor: Option<&String>, limit: Option<u32>) -> Result<CheckedPage<'_>> {
    check_cursor(cursor)?;
    let limit = match limit.unwrap_or(0) {
        0 => MAX_STORE_BOOK_PAGE,
        limit if limit <= MAX_STORE_BOOK_PAGE => limit,
        _ => {
            return Err(PluginError::invalid_params(format!(
                "limit is at most {MAX_STORE_BOOK_PAGE}"
            )))
        }
    };
    Ok(CheckedPage {
        cursor: sent(cursor),
        limit,
    })
}

/// Checks a patron id that may be left out.
///
/// # Errors
///
/// `invalid_params` for an id that is no patron's.
fn check_patron(field: &str, patron: Option<&String>) -> Result<Option<i64>> {
    sent(patron)
        .map(|id| {
            parse_patron_id(id)
                .ok_or_else(|| PluginError::invalid_params(format!("{field} is not a patron's id")))
        })
        .transpose()
}

/// Checks a work id that may be left out.
///
/// # Errors
///
/// `invalid_params` for a malformed id.
fn check_work(work_id: Option<&String>) -> Result<Option<&str>> {
    match sent(work_id) {
        Some(id) if !is_id(id) => Err(PluginError::invalid_params("the workId is malformed")),
        other => Ok(other),
    }
}

/// Checks the words of a search.
///
/// # Errors
///
/// `invalid_params` for words over the limit or with control characters.
fn check_words(query: &str) -> Result<&str> {
    if query.len() > length(MAX_SEARCH_TEXT_BYTES) || query.chars().any(char::is_control) {
        return Err(PluginError::invalid_params(format!(
            "query is at most {MAX_SEARCH_TEXT_BYTES} bytes without control characters"
        )));
    }
    Ok(query.trim())
}

/// A search of the library whose fields are well formed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckedBookSearch<'a> {
    /// The words, trimmed; `None` walks every book.
    pub query: Option<&'a str>,
    /// Whose view.
    pub for_patron: Option<i64>,
    /// The page.
    pub page: CheckedPage<'a>,
}

/// Checks a search of the library.
///
/// # Errors
///
/// `invalid_params` for text over `maxSearchTextBytes` or with control
/// characters, a malformed patron id, or a limit over `maxActivityPage`;
/// `invalid_cursor` for a malformed cursor.
pub fn check_book_search(params: &BookSearch) -> Result<CheckedBookSearch<'_>> {
    let query = sent(params.query.as_ref())
        .map(check_words)
        .transpose()?
        .filter(|query| !query.is_empty());
    Ok(CheckedBookSearch {
        query,
        for_patron: check_patron("forPatron", params.for_patron.as_ref())?,
        page: check_page(params.cursor.as_ref(), params.limit)?,
    })
}

/// Checks a lookup of one book.
///
/// # Returns
///
/// How the book is named, and whose view it is.
///
/// # Errors
///
/// `invalid_params` for a book [`check_book`] refuses or a malformed patron
/// id.
pub fn check_book_lookup(params: &BookLookup) -> Result<(BookName<'_>, Option<i64>)> {
    Ok((
        check_book(&params.book)?,
        check_patron("forPatron", params.for_patron.as_ref())?,
    ))
}

/// Checks a lookup of names.
///
/// # Returns
///
/// Whose view it is, and the page.
///
/// # Errors
///
/// As [`check_book_search`], without its text.
pub fn check_name_query(params: &NameQuery) -> Result<(Option<i64>, CheckedPage<'_>)> {
    Ok((
        check_patron("forPatron", params.for_patron.as_ref())?,
        check_page(params.cursor.as_ref(), params.limit)?,
    ))
}

/// Checks a lookup of downloads.
///
/// # Returns
///
/// The one book asked about, and the page.
///
/// # Errors
///
/// `invalid_params` for a malformed work id or a limit over
/// `maxActivityPage`; `invalid_cursor` for a malformed cursor.
pub fn check_download_query(params: &DownloadQuery) -> Result<(Option<&str>, CheckedPage<'_>)> {
    Ok((
        check_work(params.work_id.as_ref())?,
        check_page(params.cursor.as_ref(), params.limit)?,
    ))
}

/// Checks a request for a download.
///
/// # Returns
///
/// How the book is named, and the patron who asks.
///
/// # Errors
///
/// As [`check_book_lookup`].
pub fn check_download_ask(params: &DownloadAsk) -> Result<(BookName<'_>, Option<i64>)> {
    Ok((
        check_book(&params.book)?,
        check_patron("forPatron", params.for_patron.as_ref())?,
    ))
}

/// A lookup of holdings whose fields are well formed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckedHoldingQuery<'a> {
    /// Only holdings of this book.
    pub work_id: Option<&'a str>,
    /// Only what this patron has.
    pub patron: Option<i64>,
    /// The page.
    pub page: CheckedPage<'a>,
}

/// Checks a lookup of holdings.
///
/// # Errors
///
/// As [`check_download_query`], and `invalid_params` for a malformed patron
/// id.
pub fn check_holding_query(params: &HoldingQuery) -> Result<CheckedHoldingQuery<'_>> {
    Ok(CheckedHoldingQuery {
        work_id: check_work(params.work_id.as_ref())?,
        patron: check_patron("patronId", params.patron_id.as_ref())?,
        page: check_page(params.cursor.as_ref(), params.limit)?,
    })
}

/// Checks a lookup of fingerprinted copies.
///
/// # Errors
///
/// `invalid_params` for a limit over `maxActivityPage`; `invalid_cursor` for
/// a malformed cursor.
pub fn check_fingerprint_query(params: &FingerprintQuery) -> Result<CheckedPage<'_>> {
    check_page(params.cursor.as_ref(), params.limit)
}

/// Checks a read of one fingerprint.
///
/// # Errors
///
/// `invalid_params` for a digest that is not a lowercase hex SHA-256.
pub fn check_fingerprint_read(params: &FingerprintRead) -> Result<()> {
    if is_fingerprint_digest(&params.digest) {
        Ok(())
    } else {
        Err(PluginError::invalid_params(
            "the digest is not a lowercase hex SHA-256",
        ))
    }
}

/// Whether `digest` has the form of [`crate::AudioFingerprint::digest`]: 64
/// lowercase hex digits.
#[must_use]
pub fn is_fingerprint_digest(digest: &str) -> bool {
    digest.len() == 64
        && digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// A search of the stores whose fields are well formed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckedStoreSearch<'a> {
    /// The words, trimmed: at least 2 bytes.
    pub query: &'a str,
    /// Whose view.
    pub for_patron: Option<i64>,
    /// The page.
    pub page: CheckedPage<'a>,
}

/// Checks a search of the stores.
///
/// # Errors
///
/// As [`check_book_search`] with `maxStoreBookPage`, and `invalid_params` for
/// fewer than 2 bytes of text.
pub fn check_store_search(params: &StoreSearch) -> Result<CheckedStoreSearch<'_>> {
    let query = check_words(&params.query)?;
    if query.len() < 2 {
        return Err(PluginError::invalid_params("query is at least 2 bytes"));
    }
    Ok(CheckedStoreSearch {
        query,
        for_patron: check_patron("forPatron", params.for_patron.as_ref())?,
        page: check_store_page(params.cursor.as_ref(), params.limit)?,
    })
}

/// Checks the patron whose shelves are asked for.
///
/// # Errors
///
/// `invalid_params` for one that is no patron's id.
pub fn check_shelf_patron(patron_id: &str) -> Result<i64> {
    parse_patron_id(patron_id)
        .ok_or_else(|| PluginError::invalid_params("patronId is not a patron's id"))
}

/// A lookup of one shelf whose fields are well formed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckedShelfQuery<'a> {
    /// Whose shelf.
    pub patron: i64,
    /// Which shelf.
    pub shelf_id: &'a str,
    /// The page.
    pub page: CheckedPage<'a>,
}

/// Checks a lookup of one shelf.
///
/// # Errors
///
/// `invalid_params` for a malformed patron or shelf id or a limit over
/// `maxStoreBookPage`; `invalid_cursor` for a malformed cursor.
pub fn check_shelf_query(params: &ShelfQuery) -> Result<CheckedShelfQuery<'_>> {
    let patron = check_shelf_patron(&params.patron_id)?;
    if !is_id(&params.shelf_id) {
        return Err(PluginError::invalid_params("the shelfId is malformed"));
    }
    Ok(CheckedShelfQuery {
        patron,
        shelf_id: &params.shelf_id,
        page: check_store_page(params.cursor.as_ref(), params.limit)?,
    })
}

/// Checks an ask about how books go with a patron's taste.
///
/// # Returns
///
/// Whose taste.
///
/// # Errors
///
/// `invalid_params` for a malformed patron id, no books or too many, a book
/// without a title, a malformed ASIN or ISBN, more text than
/// `maxMatchTextBytes`, or a radar request for multiple books or an invalid axis count.
pub fn check_match_query(params: &MatchQuery) -> Result<i64> {
    let patron = check_shelf_patron(&params.patron_id)?;
    if params
        .radar_limit
        .is_some_and(|limit| params.books.len() != 1 || !(1..=6).contains(&limit))
    {
        return Err(PluginError::invalid_params(
            "a taste radar requires one book and 1 to 6 axes",
        ));
    }
    let most = if params.with_offers {
        MAX_OFFER_BOOKS
    } else {
        MAX_MATCH_BOOKS
    };
    if params.books.is_empty() || params.books.len() > length(most) {
        return Err(PluginError::invalid_params(format!(
            "1 to {most} books are matched at once"
        )));
    }
    let mut bytes = 0_usize;
    for book in &params.books {
        if book.title.trim().is_empty() {
            return Err(PluginError::invalid_params("a book needs a title"));
        }
        if !matches!(
            book.format.as_deref(),
            None | Some("audio" | "ebook" | "print")
        ) {
            return Err(PluginError::invalid_params("unknown book format"));
        }
        let ids = [&book.asin, &book.isbn];
        if ids
            .into_iter()
            .filter_map(|id| sent(id.as_ref()))
            .any(|id| !is_id(id))
        {
            return Err(PluginError::invalid_params("an ASIN or ISBN is malformed"));
        }
        let texts = [&book.authors, &book.series, &book.genres, &book.description];
        let texts: usize = texts.into_iter().flatten().map(String::len).sum();
        bytes = bytes.saturating_add(book.title.len()).saturating_add(texts);
    }
    if bytes > length(MAX_MATCH_TEXT_BYTES) {
        return Err(PluginError::invalid_params(format!(
            "the books' text takes at most {MAX_MATCH_TEXT_BYTES} bytes together"
        )));
    }
    Ok(patron)
}

/// A nonempty taste comparison is private to a request for that single book.
fn valid_radar(book: &crate::BookMatch, asked: &MatchQuery) -> bool {
    if book.radar.is_empty() {
        return true;
    }
    let Some(limit @ 1..=6) = asked.radar_limit else {
        return false;
    };
    book.known
        && asked.books.len() == 1
        && book.radar.len() <= length(limit)
        && book.radar.iter().all(|axis| {
            axis.share <= 1000
                && axis.book_share <= 1000
                && axis.name.len() <= 64
                && !axis.name.trim().is_empty()
                && !axis.name.chars().any(char::is_control)
        })
}

/// Checks what the host answers to `asked`: one match for each book, none
/// over 100 percent, and offers only when they were asked for. Discover
/// links go with offers for unheld books and library links with holdings.
///
/// # Errors
///
/// `internal`, which is a fault of the host; nothing of the answer reaches
/// the plugin.
pub fn check_book_matches(answer: &BookMatches, asked: &MatchQuery) -> Result<()> {
    let sound = answer.books.len() == asked.books.len()
        && answer.books.iter().zip(&asked.books).all(|(book, query)| {
            let limit = if !asked.with_offers {
                0
            } else if query.format.is_some() {
                6
            } else {
                1
            };
            book.percent <= 100
                && (book.known || book.percent == 0)
                && valid_radar(book, asked)
                && book.offers.len() <= limit
                && (book.held || book.library_url.is_none())
                && (book.discover_url.is_none() || (asked.with_offers && !book.held))
                && book.offers.iter().all(|offer| {
                    matches!(offer.audience.as_deref(), None | Some("public" | "member"))
                        && offer.credits.is_none_or(|credits| {
                            credits > 0 && offer.audience.as_deref() == Some("member")
                        })
                })
                && (asked.with_offers || book.sample_url.is_none())
        });
    if sound {
        Ok(())
    } else {
        Err(PluginError::internal("malformed book matches"))
    }
}

/// Checks that a page the host answers holds no more entries than asked.
///
/// # Errors
///
/// `internal`, which is a fault of the host; nothing of the page reaches the
/// plugin.
fn check_len(entries: usize, asked: u32) -> Result<()> {
    if entries <= length(asked) {
        Ok(())
    } else {
        Err(PluginError::internal("malformed library page"))
    }
}

/// Checks a page of books.
///
/// # Errors
///
/// `internal` for more books than `asked`.
pub fn check_book_page(page: &BookPage, asked: u32) -> Result<()> {
    check_len(page.books.len(), asked)
}

/// Checks a page of names.
///
/// # Errors
///
/// `internal` for more names than `asked`.
pub fn check_name_page(page: &NamePage, asked: u32) -> Result<()> {
    check_len(page.names.len(), asked)
}

/// Checks a page of store books.
///
/// # Errors
///
/// `internal` for more books than `asked`.
pub fn check_store_book_page(page: &StoreBookPage, asked: u32) -> Result<()> {
    check_len(page.books.len(), asked)
}

/// Whether a download in `state` is one `filter` asks for.
#[must_use]
pub fn download_matches(filter: DownloadFilter, state: DownloadState) -> bool {
    match filter {
        DownloadFilter::All => true,
        DownloadFilter::Queued => state == DownloadState::Queued,
        DownloadFilter::Downloading => state == DownloadState::Downloading,
        DownloadFilter::Acquired => state == DownloadState::Acquired,
        DownloadFilter::Failed => state == DownloadState::Failed,
    }
}

/// Checks a page of downloads.
///
/// # Errors
///
/// `internal` for more downloads than `asked`, or one `filter` leaves out.
pub fn check_download_page(page: &DownloadPage, filter: DownloadFilter, asked: u32) -> Result<()> {
    check_len(page.downloads.len(), asked)?;
    if page
        .downloads
        .iter()
        .all(|entry| download_matches(filter, entry.state))
    {
        Ok(())
    } else {
        Err(PluginError::internal("malformed library page"))
    }
}

/// Checks a page of holdings.
///
/// # Arguments
///
/// * `page` - The page.
/// * `asked` - Most holdings asked for.
/// * `identity` - Whether the caller may learn who has them.
///
/// # Errors
///
/// `internal` for more holdings than `asked`, or one that names a patron
/// without `identity`.
pub fn check_holding_page(page: &HoldingPage, asked: u32, identity: bool) -> Result<()> {
    check_len(page.holdings.len(), asked)?;
    if identity
        || page
            .holdings
            .iter()
            .all(|entry| sent(entry.patron_id.as_ref()).is_none())
    {
        Ok(())
    } else {
        Err(PluginError::internal("malformed library page"))
    }
}

/// Checks a page of fingerprinted copies.
///
/// # Errors
///
/// `internal` for more copies than `asked`, or a copy without files, with
/// more than `maxFingerprintFiles` or with a malformed digest.
pub fn check_fingerprint_page(page: &FingerprintPage, asked: u32) -> Result<()> {
    check_len(page.copies.len(), asked)?;
    let well_formed = page.copies.iter().all(|copy| {
        !copy.files.is_empty()
            && copy.files.len() <= length(MAX_FINGERPRINT_FILES)
            && copy
                .files
                .iter()
                .all(|file| is_fingerprint_digest(&file.digest))
    });
    if well_formed {
        Ok(())
    } else {
        Err(PluginError::internal("malformed library page"))
    }
}

/// Checks a lookup of store listings.
///
/// # Errors
///
/// `invalid_params` for a limit over `maxActivityPage`; `invalid_cursor` for
/// a malformed cursor.
pub fn check_listing_query(params: &ListingQuery) -> Result<CheckedPage<'_>> {
    check_page(params.cursor.as_ref(), params.limit)
}

/// Checks a page of store listings.
///
/// # Errors
///
/// `internal` for more listings than `asked`, one without a title or an
/// edition, or one whose package is a plugin key or a path, which would say
/// where the library's files are.
pub fn check_listing_page(page: &ListingPage, asked: u32) -> Result<()> {
    check_len(page.listings.len(), asked)?;
    let well_formed = page.listings.iter().all(|listing| {
        !listing.edition_id.is_empty()
            && !listing.title.is_empty()
            && listing
                .source_package
                .as_deref()
                .is_none_or(is_public_package)
    });
    if well_formed {
        Ok(())
    } else {
        Err(PluginError::internal("malformed library page"))
    }
}

/// Whether `name` has the form of [`crate::EditionListing::source_package`]:
/// a registry, then the package's name there.
#[must_use]
pub fn is_public_package(name: &str) -> bool {
    name.split_once('/').is_some_and(|(registry, package)| {
        matches!(registry, "bookclerk" | "cargo" | "npm" | "pypi")
            && !package.is_empty()
            && !package.contains([':', '#', '\\'])
            && package.split('/').count() <= if registry == "npm" { 2 } else { 1 }
    })
}

/// Checks the bytes a read of a fingerprint answers.
///
/// # Arguments
///
/// * `answer` - The answer.
/// * `offset` - The first byte asked for.
///
/// # Errors
///
/// `internal` for more than `maxFingerprintReadBytes`, or for bytes past the
/// fingerprint's own size.
pub fn check_fingerprint_bytes(answer: &FingerprintBytes, offset: u32) -> Result<()> {
    let inside = u32::try_from(answer.bytes.len())
        .ok()
        .filter(|bytes| *bytes <= MAX_FINGERPRINT_READ_BYTES)
        .is_some_and(|bytes| {
            bytes == 0
                || offset
                    .checked_add(bytes)
                    .is_some_and(|end| end <= answer.size)
        });
    if inside {
        Ok(())
    } else {
        Err(PluginError::internal("malformed fingerprint"))
    }
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
#[path = "library_tests.rs"]
mod tests;
