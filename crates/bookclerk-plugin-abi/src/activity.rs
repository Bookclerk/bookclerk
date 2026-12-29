//! Sans-IO checks for the `ACTIVITY` and `PATRONS` bindings.
//!
//! A plugin looks up and changes what patrons do with books through
//! [`crate::Activity`], and links outside accounts to patrons through
//! [`crate::Patrons`]. The guest SDK applies these checks before a call
//! leaves, and the host again before one reaches the library, so malformed
//! input never gets there. They work over plain values, which lets the fuzz
//! target and the unit tests drive the code the host runs.
//!
//! Whether the operator approved the scope a call needs, whether the patron
//! exists and what they may see are the host's checks: only it knows.

use crate::generated::{
    ActivityChange, ActivityEdit, ActivityEntry, ActivityFollowRef, ActivityKind, ActivityPage,
    ActivityQuery, BookRef, LinkCodeKind, PatronLinkParams, PatronListParams, PatronPage,
    ReadingStatus, RedeemCodeParams,
};
use crate::limits::{
    LINK_CODE_CHARS, MAX_ACTIVITY_CURSOR_BYTES, MAX_ACTIVITY_ID_BYTES, MAX_ACTIVITY_PAGE,
    MAX_PATRON_EXTERNAL_ID_BYTES, MAX_PATRON_LINK_LABEL_BYTES, MAX_WISH_TEXT_BYTES,
};
use crate::personal_state::{
    is_valid_reading_day, MAX_PERSONAL_TIMELINE_MS, MAX_REVIEW_TEXT_BYTES, MAX_REVIEW_TITLE_BYTES,
};
use crate::{PluginError, Result};

/// The part of `activity` a call is about. Each has its own consent scopes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ActivityArea {
    /// Wishes.
    Wishlist,
    /// Followed series, authors and narrators.
    Follows,
    /// Progress and reading status.
    Progress,
    /// Ratings.
    Ratings,
    /// Reviews.
    Reviews,
}

impl ActivityArea {
    /// Every area, in the order the consent screens show them.
    pub const ALL: [Self; 5] = [
        Self::Wishlist,
        Self::Follows,
        Self::Progress,
        Self::Ratings,
        Self::Reviews,
    ];

    /// The area's key under `[bindings.activity]`, which is also its name on
    /// `env.ACTIVITY` and the last part of its scope.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Wishlist => "wishlist",
            Self::Follows => "follows",
            Self::Progress => "progress",
            Self::Ratings => "ratings",
            Self::Reviews => "reviews",
        }
    }

    /// The scope that covers looking the area up.
    #[must_use]
    pub fn read_scope(self) -> String {
        format!("activity.{}:read", self.key())
    }

    /// The scope that adds who each entry belongs to.
    #[must_use]
    pub fn identity_scope(self) -> String {
        format!("activity.{}.identity:read", self.key())
    }

    /// The scope that covers changing the area.
    #[must_use]
    pub fn write_scope(self) -> String {
        format!("activity.{}:write", self.key())
    }

    /// The area an entry kind belongs to.
    #[must_use]
    pub fn of_kind(kind: ActivityKind) -> Self {
        match kind {
            ActivityKind::Wish => Self::Wishlist,
            ActivityKind::Follow => Self::Follows,
            ActivityKind::Progress | ActivityKind::ReadingStatus => Self::Progress,
            ActivityKind::Rating => Self::Ratings,
            ActivityKind::Review => Self::Reviews,
        }
    }

    /// The area a change belongs to.
    #[must_use]
    pub fn of_change(change: &ActivityChange) -> Self {
        match change {
            ActivityChange::AddWish(_) | ActivityChange::RemoveWish(_) => Self::Wishlist,
            ActivityChange::AddFollow(_) | ActivityChange::RemoveFollow(_) => Self::Follows,
            ActivityChange::SetPosition(_)
            | ActivityChange::SetFinished(_)
            | ActivityChange::SetReadingStatus(_) => Self::Progress,
            ActivityChange::SetRating(_) | ActivityChange::RemoveRating(_) => Self::Ratings,
            ActivityChange::SetReview(_) | ActivityChange::RemoveReview(_) => Self::Reviews,
        }
    }
}

/// How an [`BookRef`] names its book, once it names exactly one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BookName<'a> {
    /// The library's work id.
    Work(&'a str),
    /// The library's edition id.
    Edition(&'a str),
    /// A store's product id.
    Product {
        /// Plugin key of the store; `None` is the calling plugin.
        plugin_key: Option<&'a str>,
        /// The store's id.
        product_id: &'a str,
    },
    /// An Audible ASIN.
    Asin(&'a str),
    /// An ISBN-10 or ISBN-13.
    Isbn(&'a str),
}

/// `value` as text that was sent: `None` for an absent or empty field.
pub(crate) fn sent(value: Option<&String>) -> Option<&str> {
    value.map(String::as_str).filter(|text| !text.is_empty())
}

/// Whether `text` can be an identifier: visible ASCII, not too long.
pub(crate) fn is_id(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= limit(MAX_ACTIVITY_ID_BYTES)
        && text.bytes().all(|b| b.is_ascii_graphic())
}

/// An ABI limit as a length.
pub(crate) fn limit(max: u32) -> usize {
    usize::try_from(max).unwrap_or(usize::MAX)
}

/// The patron `patron_id` names: a user id in decimal, without a sign, a
/// leading zero or anything around it, so that one patron is never named two
/// ways.
#[must_use]
pub fn parse_patron_id(patron_id: &str) -> Option<i64> {
    if patron_id.is_empty()
        || patron_id.starts_with('0')
        || !patron_id.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    patron_id.parse().ok()
}

/// Checks that `book` names one book in one way.
///
/// # Returns
///
/// How it names it.
///
/// # Errors
///
/// `invalid_params` when no name or several are set, when `pluginKey` comes
/// without `productId`, or when the name has spaces, control or non-ASCII
/// characters or is over `maxActivityIdBytes`.
pub fn check_book(book: &BookRef) -> Result<BookName<'_>> {
    let plugin_key = sent(book.plugin_key.as_ref());
    let mut names = [
        sent(book.work_id.as_ref()).map(BookName::Work),
        sent(book.edition_id.as_ref()).map(BookName::Edition),
        sent(book.product_id.as_ref()).map(|product_id| BookName::Product {
            plugin_key,
            product_id,
        }),
        sent(book.asin.as_ref()).map(BookName::Asin),
        sent(book.isbn.as_ref()).map(BookName::Isbn),
    ]
    .into_iter()
    .flatten();
    let (Some(name), None) = (names.next(), names.next()) else {
        return Err(PluginError::invalid_params(
            "a book is named by exactly one of workId, editionId, productId, asin and isbn",
        ));
    };
    let (id, key) = match name {
        BookName::Work(id) | BookName::Edition(id) | BookName::Asin(id) | BookName::Isbn(id) => {
            if plugin_key.is_some() {
                return Err(PluginError::invalid_params(
                    "pluginKey names the store of a productId",
                ));
            }
            (id, None)
        }
        BookName::Product {
            plugin_key,
            product_id,
        } => (product_id, plugin_key),
    };
    if !is_id(id) || key.is_some_and(|key| !is_id(key)) {
        return Err(PluginError::invalid_params("the book's id is malformed"));
    }
    Ok(name)
}

/// Checks the id of a followed series or person.
///
/// # Errors
///
/// `invalid_params` for a malformed id.
fn check_follow(follow: &ActivityFollowRef) -> Result<()> {
    if is_id(&follow.id) {
        Ok(())
    } else {
        Err(PluginError::invalid_params("the follow's id is malformed"))
    }
}

/// Checks display text for a wish.
///
/// # Errors
///
/// `invalid_params` for text over its limit or with control characters.
fn check_wish_text(what: &str, text: Option<&String>) -> Result<()> {
    let Some(text) = sent(text) else {
        return Ok(());
    };
    if text.len() > limit(MAX_WISH_TEXT_BYTES) || text.chars().any(char::is_control) {
        return Err(PluginError::invalid_params(format!(
            "the wish's {what} is at most {MAX_WISH_TEXT_BYTES} bytes without control characters"
        )));
    }
    Ok(())
}

/// Checks one star rating.
///
/// # Returns
///
/// Whether there is a rating; false when it was left out.
///
/// # Errors
///
/// `invalid_params` for a number that is no rating in half steps.
fn check_stars(stars: Option<f64>) -> Result<bool> {
    // An unset optional reads as 0 on some codecs, so 0 is "left out".
    let Some(stars) = stars.filter(|stars| *stars != 0.0) else {
        return Ok(false);
    };
    let halves = stars * 2.0;
    if (1.0..=10.0).contains(&halves) && halves.fract() == 0.0 {
        Ok(true)
    } else {
        Err(PluginError::invalid_params(
            "a rating is 0.5 to 5 stars in half steps",
        ))
    }
}

/// Checks the days of a reading status.
///
/// # Errors
///
/// `invalid_params` for a day that is no calendar date.
fn check_day(name: &str, day: Option<&String>) -> Result<()> {
    match sent(day) {
        Some(day) if !is_valid_reading_day(day) => Err(PluginError::invalid_params(format!(
            "{name} must be a date, YYYY-MM-DD"
        ))),
        Some(_) | None => Ok(()),
    }
}

/// Checks a change before it leaves the guest and again before the library
/// sees it.
///
/// # Returns
///
/// The patron it is for.
///
/// # Errors
///
/// `invalid_params` for a patron id that is no patron's, a malformed book,
/// follow, rating, date or status, or text over its limit.
pub fn check_activity_edit(edit: &ActivityEdit) -> Result<i64> {
    let patron = parse_patron_id(&edit.patron_id)
        .ok_or_else(|| PluginError::invalid_params("patronId is not a patron's id"))?;
    match &edit.change {
        ActivityChange::AddWish(wish) => {
            check_book(&wish.book)?;
            check_wish_text("title", wish.title.as_ref())?;
            check_wish_text("authors", wish.authors.as_ref())?;
        }
        ActivityChange::RemoveWish(book) => {
            check_book(book)?;
        }
        ActivityChange::AddFollow(follow) | ActivityChange::RemoveFollow(follow) => {
            check_follow(follow)?;
        }
        ActivityChange::SetPosition(set) => {
            check_book(&set.book)?;
            if set.position_ms > MAX_PERSONAL_TIMELINE_MS {
                return Err(PluginError::invalid_params("positionMs is too large"));
            }
        }
        ActivityChange::SetFinished(set) => {
            check_book(&set.book)?;
        }
        ActivityChange::SetReadingStatus(set) => {
            check_book(&set.book)?;
            if set.status == ReadingStatus::Unknown {
                return Err(PluginError::invalid_params(
                    "status names a shelf, or `none` to take the book off",
                ));
            }
            check_day("startedOn", set.started_on.as_ref())?;
            check_day("finishedOn", set.finished_on.as_ref())?;
        }
        ActivityChange::SetRating(set) => {
            check_book(&set.book)?;
            let rated = [set.overall, set.performance, set.story]
                .into_iter()
                .try_fold(false, |any, stars| {
                    Ok::<_, PluginError>(check_stars(stars)? || any)
                })?;
            if !rated {
                return Err(PluginError::invalid_params(
                    "a rating sets at least one of overall, performance and story",
                ));
            }
        }
        ActivityChange::SetReview(set) => {
            check_book(&set.book)?;
            if set.text.trim().is_empty() || set.text.len() > MAX_REVIEW_TEXT_BYTES {
                return Err(PluginError::invalid_params(format!(
                    "a review's text is 1 to {MAX_REVIEW_TEXT_BYTES} bytes"
                )));
            }
            if sent(set.title.as_ref()).is_some_and(|title| title.len() > MAX_REVIEW_TITLE_BYTES) {
                return Err(PluginError::invalid_params(format!(
                    "a review's title is at most {MAX_REVIEW_TITLE_BYTES} bytes"
                )));
            }
        }
        ActivityChange::RemoveRating(remove) | ActivityChange::RemoveReview(remove) => {
            check_book(&remove.book)?;
        }
    }
    Ok(patron)
}

/// How many entries a page holds for the `limit` a caller sent.
///
/// # Errors
///
/// `invalid_params` over `maxActivityPage`.
pub(crate) fn page_limit(sent: Option<u32>) -> Result<u32> {
    match sent.unwrap_or(0) {
        0 => Ok(MAX_ACTIVITY_PAGE),
        limit if limit <= MAX_ACTIVITY_PAGE => Ok(limit),
        _ => Err(PluginError::invalid_params(format!(
            "limit is at most {MAX_ACTIVITY_PAGE}"
        ))),
    }
}

/// Checks a cursor's shape; whether it is one of the host's own is decided
/// where it is read.
///
/// # Errors
///
/// `invalid_cursor`.
pub(crate) fn check_cursor(cursor: Option<&String>) -> Result<()> {
    match sent(cursor) {
        Some(cursor)
            if cursor.len() > limit(MAX_ACTIVITY_CURSOR_BYTES)
                || !cursor.bytes().all(|b| b.is_ascii_graphic()) =>
        {
            Err(PluginError::invalid_cursor("malformed cursor"))
        }
        Some(_) | None => Ok(()),
    }
}

/// A lookup whose fields are well formed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckedQuery<'a> {
    /// The kind of entry.
    pub kind: ActivityKind,
    /// Only this patron's entries.
    pub patron: Option<i64>,
    /// Only entries about this work.
    pub work_id: Option<&'a str>,
    /// Where the page before ended.
    pub cursor: Option<&'a str>,
    /// Most entries to answer, 1 to `maxActivityPage`.
    pub limit: u32,
}

/// Checks a lookup.
///
/// # Errors
///
/// `invalid_params` for a malformed patron or work id, a work id on a lookup
/// of follows, or a limit over `maxActivityPage`; `invalid_cursor` for a
/// malformed cursor.
pub fn check_activity_query(query: &ActivityQuery) -> Result<CheckedQuery<'_>> {
    let patron = sent(query.patron_id.as_ref())
        .map(|id| {
            parse_patron_id(id)
                .ok_or_else(|| PluginError::invalid_params("patronId is not a patron's id"))
        })
        .transpose()?;
    let work_id = sent(query.work_id.as_ref());
    if work_id.is_some_and(|id| !is_id(id)) {
        return Err(PluginError::invalid_params("the workId is malformed"));
    }
    if work_id.is_some() && query.kind == ActivityKind::Follow {
        return Err(PluginError::invalid_params("a follow has no workId"));
    }
    check_cursor(query.cursor.as_ref())?;
    Ok(CheckedQuery {
        kind: query.kind,
        patron,
        work_id,
        cursor: sent(query.cursor.as_ref()),
        limit: page_limit(query.limit)?,
    })
}

/// The kind of an entry.
#[must_use]
pub fn entry_kind(entry: &ActivityEntry) -> ActivityKind {
    match entry {
        ActivityEntry::Wish(_) => ActivityKind::Wish,
        ActivityEntry::Follow(_) => ActivityKind::Follow,
        ActivityEntry::Progress(_) => ActivityKind::Progress,
        ActivityEntry::ReadingStatus(_) => ActivityKind::ReadingStatus,
        ActivityEntry::Rating(_) => ActivityKind::Rating,
        ActivityEntry::Review(_) => ActivityKind::Review,
    }
}

/// The patron an entry names, if it names one.
#[must_use]
pub fn entry_patron(entry: &ActivityEntry) -> Option<&str> {
    let patron = match entry {
        ActivityEntry::Wish(e) => &e.patron_id,
        ActivityEntry::Follow(e) => &e.patron_id,
        ActivityEntry::Progress(e) => &e.patron_id,
        ActivityEntry::ReadingStatus(e) => &e.patron_id,
        ActivityEntry::Rating(e) => &e.patron_id,
        ActivityEntry::Review(e) => &e.patron_id,
    };
    sent(patron.as_ref())
}

/// Checks a page the host answers: entries of the kind asked for, no more
/// than asked, and nobody named without the `.identity` scope.
///
/// # Arguments
///
/// * `page` - The page.
/// * `query` - What was asked.
/// * `identity` - Whether the caller may learn who entries belong to.
///
/// # Errors
///
/// `internal` for a page that breaks one of them, which is a fault of the
/// host; nothing of it reaches the plugin.
pub fn check_activity_page(
    page: &ActivityPage,
    query: &CheckedQuery<'_>,
    identity: bool,
) -> Result<()> {
    let ok = page.entries.len() <= limit(query.limit)
        && page.entries.iter().all(|entry| {
            entry_kind(entry) == query.kind && (identity || entry_patron(entry).is_none())
        });
    if ok {
        Ok(())
    } else {
        Err(PluginError::internal("malformed activity page"))
    }
}

/// Checks a request for a page of patrons.
///
/// # Returns
///
/// Where the page before ended, and how many patrons to answer.
///
/// # Errors
///
/// `invalid_params` for a limit over `maxActivityPage`, `invalid_cursor` for
/// a malformed cursor.
pub fn check_patron_list(params: &PatronListParams) -> Result<(Option<i64>, u32)> {
    check_cursor(params.cursor.as_ref())?;
    let after = sent(params.cursor.as_ref())
        .map(|cursor| {
            parse_patron_id(cursor).ok_or_else(|| PluginError::invalid_cursor("unknown cursor"))
        })
        .transpose()?;
    Ok((after, page_limit(params.limit)?))
}

/// Checks a page of patrons the host answers.
///
/// # Errors
///
/// `internal` when it holds more than `limit` patrons.
pub fn check_patron_page(page: &PatronPage, max: u32) -> Result<()> {
    if page.patrons.len() <= limit(max) {
        Ok(())
    } else {
        Err(PluginError::internal("malformed patron page"))
    }
}

/// Checks an outside account's id.
///
/// # Errors
///
/// `invalid_params` when it is empty, over `maxPatronExternalIdBytes`, or
/// holds a control character.
pub fn check_external_id(external_id: &str) -> Result<()> {
    if external_id.is_empty()
        || external_id.len() > limit(MAX_PATRON_EXTERNAL_ID_BYTES)
        || external_id.chars().any(char::is_control)
    {
        return Err(PluginError::invalid_params(format!(
            "externalId is 1 to {MAX_PATRON_EXTERNAL_ID_BYTES} bytes without control characters"
        )));
    }
    Ok(())
}

/// Whether `c` can make a label read as something it is not: a control
/// character, one that changes the direction of the text around it, or one
/// that shows nothing (Unicode's default-ignorable code points, the line and
/// paragraph separators, and the blank Braille pattern).
fn is_deceptive(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{ad}'
                | '\u{34f}'
                | '\u{61c}'
                | '\u{115f}'..='\u{1160}'
                | '\u{17b4}'..='\u{17b5}'
                | '\u{180b}'..='\u{180f}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{2800}'
                | '\u{3164}'
                | '\u{fe00}'..='\u{fe0f}'
                | '\u{feff}'
                | '\u{ffa0}'
                | '\u{fff0}'..='\u{fff8}'
                | '\u{1bca0}'..='\u{1bca3}'
                | '\u{1d173}'..='\u{1d17a}'
                | '\u{e0000}'..='\u{e0fff}'
        )
}

/// Checks a request for a link address. The label is shown to the patron who
/// confirms the link, so it must read as what it is.
///
/// # Errors
///
/// `invalid_params` for a malformed `externalId`, or a label that is blank,
/// over `maxPatronLinkLabelBytes`, or holds a control, invisible or
/// text-direction character.
pub fn check_patron_link(params: &PatronLinkParams) -> Result<()> {
    check_external_id(&params.external_id)?;
    if params.label.trim().is_empty()
        || params.label.len() > limit(MAX_PATRON_LINK_LABEL_BYTES)
        || params.label.chars().any(is_deceptive)
    {
        return Err(PluginError::invalid_params(format!(
            "label is 1 to {MAX_PATRON_LINK_LABEL_BYTES} bytes without control or invisible \
             characters"
        )));
    }
    Ok(())
}

/// Longest text read as a link code, in UTF-8 bytes: the code with a space
/// or hyphen around every character, and room to spare.
const MAX_TYPED_CODE_BYTES: usize = 64;

/// Characters of the base64url text of a SHA-256.
const CODE_HASH_CHARS: usize = 43;

/// The canonical form of a link code a person typed: capitals, without
/// spaces and hyphens, and with the letters Crockford's base 32 reads as
/// digits (`O` as 0, `I` and `L` as 1). A code's hash is that of this form.
///
/// # Returns
///
/// The `linkCodeChars` characters; `None` for text that is no code.
#[must_use]
pub fn normalize_link_code(typed: &str) -> Option<String> {
    if typed.len() > MAX_TYPED_CODE_BYTES {
        return None;
    }
    let code: String = typed
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            other => other,
        })
        .collect();
    let symbol = |b: u8| b.is_ascii_digit() || (b.is_ascii_uppercase() && b != b'U');
    (code.len() == limit(LINK_CODE_CHARS) && code.bytes().all(symbol)).then_some(code)
}

/// A link code as a checked [`RedeemCodeParams`] names it.
#[derive(Clone, PartialEq, Eq)]
pub enum LinkCodeRef {
    /// The code, in the form [`normalize_link_code`] gives it.
    Code(String),
    /// Its SHA-256, as unpadded base64url.
    Hash(String),
}

impl std::fmt::Debug for LinkCodeRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Code(_) => "Code(<redacted>)",
            Self::Hash(_) => "Hash(<redacted>)",
        })
    }
}

/// A checked [`RedeemCodeParams`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedRedeem {
    /// The code to use up.
    pub code: LinkCodeRef,
    /// The account to link when it is a patron's code; `None` when it is
    /// the library's.
    pub account: Option<PatronLinkParams>,
}

/// Checks a call that uses up a link code.
///
/// # Errors
///
/// `invalid_params` when not exactly one of `code` and `codeHash` is set, for
/// a malformed hash, for a patron's code without an account
/// [`check_patron_link`] accepts, and for a library's code with one.
/// `not_found` for text that can be no code, as for a code nobody made: the
/// person may have mistyped it.
pub fn check_redeem_code(params: &RedeemCodeParams) -> Result<CheckedRedeem> {
    let code = match (&params.code, &params.code_hash) {
        (Some(typed), None) => LinkCodeRef::Code(
            normalize_link_code(typed)
                .ok_or_else(|| PluginError::not_found("no such link code"))?,
        ),
        (None, Some(hash)) => {
            let encoded = hash.len() == CODE_HASH_CHARS
                && hash
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
            if !encoded {
                return Err(PluginError::invalid_params(
                    "codeHash is a SHA-256 as unpadded base64url",
                ));
            }
            LinkCodeRef::Hash(hash.clone())
        }
        _ => {
            return Err(PluginError::invalid_params(
                "set exactly one of code and codeHash",
            ))
        }
    };
    let account = match (params.kind, &params.external_id, &params.label) {
        (LinkCodeKind::Patron, Some(external_id), Some(label)) => {
            let account = PatronLinkParams {
                external_id: external_id.clone(),
                label: label.clone(),
            };
            check_patron_link(&account)?;
            Some(account)
        }
        (LinkCodeKind::Library, None, None) => None,
        (LinkCodeKind::Patron, _, _) => {
            return Err(PluginError::invalid_params(
                "a patron's code needs externalId and label",
            ))
        }
        (LinkCodeKind::Library, _, _) => {
            return Err(PluginError::invalid_params(
                "a library's code links no account: leave out externalId and label",
            ))
        }
    };
    Ok(CheckedRedeem { code, account })
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
#[path = "activity_tests.rs"]
mod tests;
