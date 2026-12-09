//! Shared oracle for the `shelf_request` fuzz target and the
//! `bookclerk-discover` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is what a signed-in patron sends
//! `GET /api/discover/shelves/{shelf_id}`, read by
//! [`parse_shelf_page_request`]. An input is the `{shelf_id}` path part, a
//! zero byte, then the raw query string; an input without a zero byte, or
//! with a part that is not UTF-8 (a path part and a query string always
//! are), is not checked.
//!
//! The oracle reads the query itself: pieces split on `&` (empty pieces
//! skipped), each split at its first `=`, `+` read as a space and `%XX`
//! as that byte (any other `%` kept), then read as UTF-8 with bad bytes
//! replaced. The request is accepted exactly when the id is 1 to 200
//! bytes of ASCII lowercase letters, digits, `:`, `_` or `-`; none of
//! `offset`, `limit` and `sort` is given twice; `offset` and `limit`,
//! when given, are 1 to 6 ASCII digits; `offset` is at most 10,000; and
//! `sort`, when given, is `best`, `newest`, `price`, `shortest` or
//! `longest`. An accepted request keeps the id unchanged, `offset`
//! (default 0), `limit` cut to 1..=96 (default 48) and the sort (default
//! `best`). A refused one names the first of those rules it breaks, in
//! that order (a repeated parameter is found as the query is read).

use bookclerk_discover::{parse_shelf_page_request, ShelfRequestError, ShelfSort};

/// Largest input worth checking.
pub const MAX_INPUT_BYTES: usize = 4 * 1024;

/// Decodes one form-encoded part, as the oracle documents.
fn decode(part: &[u8]) -> String {
    fn hex(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    }
    let mut out = Vec::with_capacity(part.len());
    let mut i = 0;
    while i < part.len() {
        match part[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < part.len() => match (hex(part[i + 1]), hex(part[i + 2])) {
                (Some(h), Some(l)) => {
                    out.push(h * 16 + l);
                    i += 3;
                    continue;
                }
                _ => out.push(b'%'),
            },
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// What the oracle expects for `id` and `query`.
fn expected(id: &str, query: &str) -> Result<(String, usize, usize, ShelfSort), ShelfRequestError> {
    let id_ok = !id.is_empty()
        && id.len() <= 200
        && id
            .chars()
            .all(|c| matches!(c, 'a'..='z' | '0'..='9' | ':' | '_' | '-' | '.'));
    if !id_ok {
        return Err(ShelfRequestError::ShelfId);
    }
    let (mut offset, mut limit, mut sort): (Option<String>, Option<String>, Option<String>) =
        (None, None, None);
    for piece in query.as_bytes().split(|&b| b == b'&') {
        if piece.is_empty() {
            continue;
        }
        let (k, v) = match piece.iter().position(|&b| b == b'=') {
            Some(at) => (&piece[..at], &piece[at + 1..]),
            None => (piece, &piece[piece.len()..]),
        };
        let (name, slot) = match decode(k).as_str() {
            "offset" => ("offset", &mut offset),
            "limit" => ("limit", &mut limit),
            "sort" => ("sort", &mut sort),
            _ => continue,
        };
        if slot.is_some() {
            return Err(ShelfRequestError::Repeated(name));
        }
        *slot = Some(decode(v));
    }
    let number = |name: &'static str, raw: &str| -> Result<usize, ShelfRequestError> {
        if (1..=6).contains(&raw.len()) && raw.chars().all(|c| c.is_ascii_digit()) {
            Ok(raw
                .chars()
                .fold(0, |n, c| n * 10 + (c as usize - '0' as usize)))
        } else {
            Err(ShelfRequestError::Number(name))
        }
    };
    let offset = offset.map_or(Ok(0), |raw| number("offset", &raw))?;
    if offset > 10_000 {
        return Err(ShelfRequestError::OffsetTooLarge);
    }
    let limit = limit.map_or(Ok(48), |raw| number("limit", &raw).map(|n| n.clamp(1, 96)))?;
    let sort = match sort.as_deref() {
        None | Some("best") => ShelfSort::Best,
        Some("newest") => ShelfSort::Newest,
        Some("price") => ShelfSort::Price,
        Some("shortest") => ShelfSort::Shortest,
        Some("longest") => ShelfSort::Longest,
        Some(_) => return Err(ShelfRequestError::Sort),
    };
    Ok((id.to_string(), offset, limit, sort))
}

/// Checks one input against the parser.
///
/// # Returns
///
/// `true` when the parser accepted it, `false` when it refused it or the
/// input was not checked.
///
/// # Panics
///
/// When the parser and the oracle disagree.
pub fn check(data: &[u8]) -> bool {
    if data.len() > MAX_INPUT_BYTES {
        return false;
    }
    let Some(at) = data.iter().position(|&b| b == 0) else {
        return false;
    };
    let (Ok(id), Ok(query)) = (
        std::str::from_utf8(&data[..at]),
        std::str::from_utf8(&data[at + 1..]),
    ) else {
        return false;
    };
    let got = parse_shelf_page_request(id, query)
        .map(|r| (r.id.as_str().to_string(), r.offset, r.limit, r.sort));
    let want = expected(id, query);
    assert_eq!(got, want, "id {id:?} query {query:?}");
    got.is_ok()
}
