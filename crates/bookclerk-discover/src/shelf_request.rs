//! What a patron sends `GET /api/discover/shelves/{shelf_id}`: the shelf id
//! in the path and the `offset`, `limit` and `sort` query parameters.
//!
//! Parsing is sans-IO over the raw path part and query string, so the
//! `shelf_request` fuzz target and its corpus replay drive the same code
//! the route does (`docs/adr/untrusted-input-fuzzing.md`).

use crate::shelves::ShelfSort;

/// Longest shelf id, in bytes. Ids are short slugs (`author:ada-author`,
/// `starter_genre:fantasy`); a heading's slug is cut well below this.
pub const SHELF_ID_MAX_BYTES: usize = 200;

/// Titles a See all page holds when `limit` is absent.
pub const SHELF_PAGE_DEFAULT: usize = 48;

/// Most titles one See all page holds; a larger `limit` is cut to it.
pub const SHELF_PAGE_MAX: usize = 96;

/// Largest `offset` accepted. A stored shelf holds at most
/// [`crate::SHELF_DEPTH`] titles, so anything past this is a mistake.
pub const SHELF_OFFSET_MAX: usize = 10_000;

/// Most decimal digits `offset` or `limit` may carry.
const NUMBER_MAX_DIGITS: usize = 6;

/// A Discover shelf id as the feed gives it: 1 to [`SHELF_ID_MAX_BYTES`]
/// bytes of ASCII lowercase letters, digits, `:`, `_`, `-` and `.` (a feed
/// id may hold a `.`, as in `feed:chirp:top.deals`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShelfId(String);

impl ShelfId {
    /// Reads a shelf id from its path part.
    ///
    /// # Errors
    ///
    /// [`ShelfRequestError::ShelfId`] when it is empty, too long or holds
    /// any other byte.
    pub fn parse(raw: &str) -> Result<Self, ShelfRequestError> {
        let ok = !raw.is_empty()
            && raw.len() <= SHELF_ID_MAX_BYTES
            && raw.bytes().all(|b| {
                b.is_ascii_lowercase()
                    || b.is_ascii_digit()
                    || matches!(b, b':' | b'_' | b'-' | b'.')
            });
        if ok {
            Ok(Self(raw.to_string()))
        } else {
            Err(ShelfRequestError::ShelfId)
        }
    }

    /// The id as the feed spells it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// One See all page, read from a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShelfPageRequest {
    /// The shelf.
    pub id: ShelfId,
    /// How its titles are ordered.
    pub sort: ShelfSort,
    /// Titles to skip, at most [`SHELF_OFFSET_MAX`].
    pub offset: usize,
    /// Titles to return, 1 to [`SHELF_PAGE_MAX`].
    pub limit: usize,
}

/// Why a See all request was refused (a 400 answer).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ShelfRequestError {
    /// The shelf id is empty, too long or holds a byte a shelf id never has.
    #[error("shelf id must be 1 to 200 lowercase letters, digits, ':', '_' or '-'")]
    ShelfId,
    /// A query parameter was given twice.
    #[error("query parameter `{0}` is given more than once")]
    Repeated(&'static str),
    /// `offset` or `limit` is not a plain decimal number of up to six digits.
    #[error("query parameter `{0}` must be a whole number of up to six digits")]
    Number(&'static str),
    /// `offset` is past [`SHELF_OFFSET_MAX`].
    #[error("offset must be at most 10000")]
    OffsetTooLarge,
    /// `sort` names no order.
    #[error("sort must be best, newest, price, shortest or longest")]
    Sort,
}

/// Reads `offset` or `limit`: one to [`NUMBER_MAX_DIGITS`] ASCII digits.
fn parse_number(name: &'static str, raw: &str) -> Result<usize, ShelfRequestError> {
    if raw.is_empty() || raw.len() > NUMBER_MAX_DIGITS || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ShelfRequestError::Number(name));
    }
    raw.parse().map_err(|_| ShelfRequestError::Number(name))
}

/// Reads a `sort` value.
fn parse_sort(raw: &str) -> Result<ShelfSort, ShelfRequestError> {
    match raw {
        "best" => Ok(ShelfSort::Best),
        "newest" => Ok(ShelfSort::Newest),
        "price" => Ok(ShelfSort::Price),
        "shortest" => Ok(ShelfSort::Shortest),
        "longest" => Ok(ShelfSort::Longest),
        _ => Err(ShelfRequestError::Sort),
    }
}

/// Reads a See all request from its shelf id path part and its query string.
///
/// The query is `application/x-www-form-urlencoded`. `offset` (default 0,
/// at most [`SHELF_OFFSET_MAX`]), `limit` (default [`SHELF_PAGE_DEFAULT`];
/// 0 reads as 1 and anything over [`SHELF_PAGE_MAX`] as that) and `sort`
/// (default `best`) are each read at most once; other parameters are
/// ignored.
///
/// # Arguments
///
/// * `shelf_id` - The `{shelf_id}` path part, already percent-decoded.
/// * `query` - The raw query string, without the `?`; empty when absent.
///
/// # Errors
///
/// A [`ShelfRequestError`] naming what is wrong.
pub fn parse_shelf_page_request(
    shelf_id: &str,
    query: &str,
) -> Result<ShelfPageRequest, ShelfRequestError> {
    let id = ShelfId::parse(shelf_id)?;
    let (mut offset, mut limit, mut sort) = (None, None, None);
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        let (name, slot): (&'static str, &mut Option<String>) = match key.as_ref() {
            "offset" => ("offset", &mut offset),
            "limit" => ("limit", &mut limit),
            "sort" => ("sort", &mut sort),
            _ => continue,
        };
        if slot.replace(value.into_owned()).is_some() {
            return Err(ShelfRequestError::Repeated(name));
        }
    }
    let offset = match offset {
        Some(raw) => parse_number("offset", &raw)?,
        None => 0,
    };
    if offset > SHELF_OFFSET_MAX {
        return Err(ShelfRequestError::OffsetTooLarge);
    }
    let limit = match limit {
        Some(raw) => parse_number("limit", &raw)?.clamp(1, SHELF_PAGE_MAX),
        None => SHELF_PAGE_DEFAULT,
    };
    let sort = match sort {
        Some(raw) => parse_sort(&raw)?,
        None => ShelfSort::Best,
    };
    Ok(ShelfPageRequest {
        id,
        sort,
        offset,
        limit,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_request_reads_with_defaults() {
        let req = parse_shelf_page_request("author:ada-author", "").unwrap();
        assert_eq!(req.id.as_str(), "author:ada-author");
        let feed = parse_shelf_page_request("feed:chirp:top.deals", "").unwrap();
        assert_eq!(feed.id.as_str(), "feed:chirp:top.deals");
        assert_eq!(
            (req.offset, req.limit, req.sort),
            (0, SHELF_PAGE_DEFAULT, ShelfSort::Best)
        );
        let req =
            parse_shelf_page_request("from_audible", "offset=48&limit=500&sort=price&x=1").unwrap();
        assert_eq!(
            (req.offset, req.limit, req.sort),
            (48, SHELF_PAGE_MAX, ShelfSort::Price)
        );
        assert_eq!(parse_shelf_page_request("a", "limit=0").unwrap().limit, 1);
        assert_eq!(
            parse_shelf_page_request("a", "sort=%6Eewest").unwrap().sort,
            ShelfSort::Newest
        );
    }

    #[test]
    fn a_bad_request_is_refused() {
        let err = |id: &str, q: &str| parse_shelf_page_request(id, q).unwrap_err();
        assert_eq!(err("", ""), ShelfRequestError::ShelfId);
        assert_eq!(err("Author:X", ""), ShelfRequestError::ShelfId);
        assert_eq!(err(&"a".repeat(201), ""), ShelfRequestError::ShelfId);
        assert_eq!(err("a", "sort=rating"), ShelfRequestError::Sort);
        assert_eq!(
            err("a", "offset=1&offset=2"),
            ShelfRequestError::Repeated("offset")
        );
        assert_eq!(err("a", "limit=+5"), ShelfRequestError::Number("limit"));
        assert_eq!(
            err("a", "offset=1234567"),
            ShelfRequestError::Number("offset")
        );
        assert_eq!(err("a", "offset=10001"), ShelfRequestError::OffsetTooLarge);
    }
}
