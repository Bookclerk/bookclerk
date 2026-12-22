//! Validation of `ContentSource.readPersonalState` and `writePersonalState`
//! replies before the host merges an account holder's own state (listening
//! position, finished flag, ratings, review) from a storefront.
//!
//! Both replies are bytes a jailed storefront guest produced, so the host
//! checks them here, sans-IO, against the request and the bounds below. The
//! `personal_state_reply` fuzz target drives these functions
//! (`fuzz/oracles/personal_state_reply.rs`) with the same code the host runs.
//! See `docs/adr/store-personal-state.md`.

use crate::{
    PersonalFields, PersonalStateEntry, PluginError, ReadPersonalStateResult,
    WritePersonalStateResult, MAX_REFRESHED_CREDENTIAL_BYTES, MAX_SCAN_CURSOR_BYTES,
};

/// Most product ids in one call, changes in one write, and entries or
/// outcomes in one reply.
pub const MAX_PERSONAL_STATE_BATCH: usize = crate::plugin_capnp::MAX_PERSONAL_STATE_BATCH as usize;

/// Longest review title in bytes.
pub const MAX_REVIEW_TITLE_BYTES: usize = crate::plugin_capnp::MAX_REVIEW_TITLE_BYTES as usize;

/// Longest review text in bytes.
pub const MAX_REVIEW_TEXT_BYTES: usize = crate::plugin_capnp::MAX_REVIEW_TEXT_BYTES as usize;

/// Longest store product id in bytes.
pub const MAX_PERSONAL_PRODUCT_ID_BYTES: usize = 256;

/// Longest outcome `code` or `message` in bytes.
pub const MAX_PERSONAL_OUTCOME_TEXT_BYTES: usize = 1024;

/// Highest star rating a store may report or receive.
pub const MAX_STAR_RATING: u32 = 5;

/// Highest `ratingSteps` a store may report: the top of the largest scale
/// (`points` out of 100).
pub const MAX_RATING_STEPS: u32 = 100;

/// Most identifiers on one title the host asks about by identifiers.
pub const MAX_PERSONAL_TITLE_IDENTIFIERS: usize =
    crate::plugin_capnp::MAX_PERSONAL_TITLE_IDENTIFIERS as usize;

/// Longest store reference for a title in bytes.
pub const MAX_PERSONAL_STORE_REF_BYTES: usize =
    crate::plugin_capnp::MAX_PERSONAL_STORE_REF_BYTES as usize;

/// Whether `fields` names any part of a patron's state.
///
/// # Arguments
///
/// * `fields` - The fields a capability or call covers.
///
/// # Returns
///
/// `true` when at least one field is set.
#[must_use]
pub fn any_personal_field(fields: &PersonalFields) -> bool {
    fields.position
        || fields.finished
        || fields.ratings
        || fields.review
        || fields.reading_status
        || fields.reading_dates
}

/// Whether `day` is a calendar date written `YYYY-MM-DD` (years 1000 to
/// 9999), the form `startedOn` and `finishedOn` carry.
///
/// # Arguments
///
/// * `day` - The date the guest sent.
///
/// # Returns
///
/// `true` when the date exists in the proleptic Gregorian calendar.
#[must_use]
pub fn is_valid_reading_day(day: &str) -> bool {
    let bytes = day.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let number = |range: std::ops::Range<usize>| -> Option<u32> {
        let part = day.get(range)?;
        if !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        part.parse().ok()
    };
    let (Some(year), Some(month), Some(date)) = (number(0..4), number(5..7), number(8..10)) else {
        return false;
    };
    if year < 1000 || !(1..=12).contains(&month) || date == 0 {
        return false;
    }
    let leap = (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
    let days = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    date <= days
}

/// Longest position or runtime a store may report, in milliseconds
/// (1,000 hours; the longest audiobooks run about 150).
pub const MAX_PERSONAL_TIMELINE_MS: u64 = 1_000 * 60 * 60 * 1_000;

/// The entry field that broke a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersonalStateField {
    /// `productId` was empty, too long, or held a control character.
    ProductId,
    /// `positionMs` or `runtimeMs` was over [`MAX_PERSONAL_TIMELINE_MS`].
    Timeline,
    /// A star rating was over [`MAX_STAR_RATING`], or `ratingSteps` over
    /// [`MAX_RATING_STEPS`].
    Rating,
    /// `startedOn` or `finishedOn` was not a `YYYY-MM-DD` calendar date.
    ReadingDate,
    /// `storeRef` was over [`MAX_PERSONAL_STORE_REF_BYTES`] or held a
    /// control character.
    StoreRef,
    /// `reviewTitle` was over [`MAX_REVIEW_TITLE_BYTES`] or held a control
    /// character.
    ReviewTitle,
    /// `reviewText` was over [`MAX_REVIEW_TEXT_BYTES`] or held a control
    /// character other than a line break or tab.
    ReviewText,
}

impl PersonalStateField {
    /// The field's wire name, for messages.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ProductId => "productId",
            Self::Timeline => "positionMs/runtimeMs",
            Self::Rating => "rating",
            Self::ReadingDate => "startedOn/finishedOn",
            Self::StoreRef => "storeRef",
            Self::ReviewTitle => "reviewTitle",
            Self::ReviewText => "reviewText",
        }
    }
}

/// Why the host refused a personal-state reply; nothing from a refused reply
/// is merged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PersonalStateReplyError {
    /// The reply carried more than [`MAX_PERSONAL_STATE_BATCH`] entries or
    /// outcomes.
    TooMany {
        /// Items the reply carried.
        count: usize,
    },
    /// An entry or outcome named a product the host did not ask about.
    Unasked {
        /// Position of the item in the reply.
        index: usize,
    },
    /// Two entries or outcomes named the same product.
    Duplicate {
        /// Position of the second item with the product id.
        index: usize,
    },
    /// An entry field broke a bound.
    Entry {
        /// Position of the entry in the reply.
        index: usize,
        /// The field that broke a rule.
        field: PersonalStateField,
    },
    /// An outcome's `code` or `message` was over
    /// [`MAX_PERSONAL_OUTCOME_TEXT_BYTES`].
    OutcomeText {
        /// Position of the outcome in the reply.
        index: usize,
    },
    /// `stopCode` or `stopMessage` was over
    /// [`MAX_PERSONAL_OUTCOME_TEXT_BYTES`], or a `stopMessage` or
    /// `stopRetryAfterMs` came without a `stopCode`.
    Stop,
    /// `nextCursor` or `syncToken` was over [`MAX_SCAN_CURSOR_BYTES`].
    CursorTooLong,
    /// `nextCursor` named the page the host just asked for, so following it
    /// would loop.
    CursorRepeats,
    /// `refreshedCredentials` was over [`MAX_REFRESHED_CREDENTIAL_BYTES`].
    CredentialsTooLong,
}

impl std::fmt::Display for PersonalStateReplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooMany { count } => write!(
                f,
                "personal-state reply carries {count} items, at most {MAX_PERSONAL_STATE_BATCH}"
            ),
            Self::Unasked { index } => {
                write!(f, "personal-state item {index} names a product not asked for")
            }
            Self::Duplicate { index } => {
                write!(f, "personal-state item {index} repeats an earlier product")
            }
            Self::Entry { index, field } => write!(
                f,
                "personal-state entry {index} has an invalid {}",
                field.as_str()
            ),
            Self::OutcomeText { index } => {
                write!(f, "personal-state outcome {index} has an over-long code or message")
            }
            Self::Stop => f.write_str(
                "personal-state stop has an over-long code or message, or no code",
            ),
            Self::CursorTooLong => write!(
                f,
                "personal-state cursor or sync token is over {MAX_SCAN_CURSOR_BYTES} bytes"
            ),
            Self::CursorRepeats => {
                f.write_str("personal-state nextCursor repeats the cursor asked for")
            }
            Self::CredentialsTooLong => write!(
                f,
                "personal-state refreshed credentials are over {MAX_REFRESHED_CREDENTIAL_BYTES} bytes"
            ),
        }
    }
}

impl std::error::Error for PersonalStateReplyError {}

impl From<PersonalStateReplyError> for PluginError {
    fn from(err: PersonalStateReplyError) -> Self {
        Self::invalid_params(err.to_string())
    }
}

/// Whether `id` is a usable store product id: not empty, at most
/// [`MAX_PERSONAL_PRODUCT_ID_BYTES`], and free of control characters.
///
/// # Arguments
///
/// * `id` - The product id the guest sent.
///
/// # Returns
///
/// `true` when the host may key state by it.
#[must_use]
pub fn is_valid_personal_product_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_PERSONAL_PRODUCT_ID_BYTES && !id.chars().any(char::is_control)
}

/// Whether `text` holds a control character other than a line break or tab.
fn has_stray_control(text: &str) -> bool {
    text.chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
}

/// The first field of `entry` that breaks a bound, if any.
fn entry_fault(entry: &PersonalStateEntry) -> Option<PersonalStateField> {
    if !is_valid_personal_product_id(&entry.product_id) {
        return Some(PersonalStateField::ProductId);
    }
    if [entry.position_ms, entry.runtime_ms]
        .into_iter()
        .flatten()
        .any(|ms| ms > MAX_PERSONAL_TIMELINE_MS)
    {
        return Some(PersonalStateField::Timeline);
    }
    if [
        entry.rating_overall,
        entry.rating_performance,
        entry.rating_story,
    ]
    .into_iter()
    .flatten()
    .any(|stars| stars > MAX_STAR_RATING)
    {
        return Some(PersonalStateField::Rating);
    }
    if entry
        .rating_steps
        .is_some_and(|steps| steps > MAX_RATING_STEPS)
    {
        return Some(PersonalStateField::Rating);
    }
    if [entry.started_on.as_deref(), entry.finished_on.as_deref()]
        .into_iter()
        .flatten()
        .any(|day| !is_valid_reading_day(day))
    {
        return Some(PersonalStateField::ReadingDate);
    }
    if entry
        .store_ref
        .as_deref()
        .is_some_and(|r| r.len() > MAX_PERSONAL_STORE_REF_BYTES || r.chars().any(char::is_control))
    {
        return Some(PersonalStateField::StoreRef);
    }
    if entry
        .review_title
        .as_deref()
        .is_some_and(|t| t.len() > MAX_REVIEW_TITLE_BYTES || t.chars().any(char::is_control))
    {
        return Some(PersonalStateField::ReviewTitle);
    }
    if entry
        .review_text
        .as_deref()
        .is_some_and(|t| t.len() > MAX_REVIEW_TEXT_BYTES || has_stray_control(t))
    {
        return Some(PersonalStateField::ReviewText);
    }
    None
}

/// Checks the product id at `index` was asked for (when `asked` is not empty)
/// and is not a repeat of an earlier one.
///
/// # Errors
///
/// Returns [`PersonalStateReplyError::Unasked`] or
/// [`PersonalStateReplyError::Duplicate`].
fn check_product(
    index: usize,
    id: &str,
    earlier: &[&str],
    asked: &[String],
) -> Result<(), PersonalStateReplyError> {
    if !asked.is_empty() && !asked.iter().any(|a| a == id) {
        return Err(PersonalStateReplyError::Unasked { index });
    }
    if earlier.contains(&id) {
        return Err(PersonalStateReplyError::Duplicate { index });
    }
    Ok(())
}

/// Validates a `readPersonalState` reply against the request it answers.
///
/// # Arguments
///
/// * `result` - The decoded reply (untrusted).
/// * `asked` - The product ids the host sent; empty for a delta read, where
///   any product may appear.
/// * `cursor` - The cursor the host sent; a `nextCursor` equal to it is a loop.
///
/// # Errors
///
/// Returns the first rule the reply breaks.
pub fn validate_read_personal_state(
    result: &ReadPersonalStateResult,
    asked: &[String],
    cursor: &str,
) -> Result<(), PersonalStateReplyError> {
    if result.entries.len() > MAX_PERSONAL_STATE_BATCH {
        return Err(PersonalStateReplyError::TooMany {
            count: result.entries.len(),
        });
    }
    let mut seen: Vec<&str> = Vec::with_capacity(result.entries.len());
    for (index, entry) in result.entries.iter().enumerate() {
        if let Some(field) = entry_fault(entry) {
            return Err(PersonalStateReplyError::Entry { index, field });
        }
        check_product(index, &entry.product_id, &seen, asked)?;
        seen.push(&entry.product_id);
    }
    let cursor_limit = usize::try_from(MAX_SCAN_CURSOR_BYTES).unwrap_or(usize::MAX);
    if result.next_cursor.len() > cursor_limit || result.sync_token.len() > cursor_limit {
        return Err(PersonalStateReplyError::CursorTooLong);
    }
    if !result.next_cursor.is_empty() && result.next_cursor == cursor {
        return Err(PersonalStateReplyError::CursorRepeats);
    }
    check_credentials(result.refreshed_credentials.as_deref())
}

/// Validates a `writePersonalState` reply against the changes it answers.
///
/// # Arguments
///
/// * `result` - The decoded reply (untrusted).
/// * `sent` - The product ids of the changes the host sent.
///
/// # Errors
///
/// Returns the first rule the reply breaks.
pub fn validate_write_personal_state(
    result: &WritePersonalStateResult,
    sent: &[String],
) -> Result<(), PersonalStateReplyError> {
    if result.outcomes.len() > MAX_PERSONAL_STATE_BATCH {
        return Err(PersonalStateReplyError::TooMany {
            count: result.outcomes.len(),
        });
    }
    let mut seen: Vec<&str> = Vec::with_capacity(result.outcomes.len());
    for (index, outcome) in result.outcomes.iter().enumerate() {
        // Every change the host sends names a product, so an outcome for
        // any other id (an empty `sent` included) is unasked.
        if !sent.contains(&outcome.product_id) {
            return Err(PersonalStateReplyError::Unasked { index });
        }
        // The ids the host sends are valid, but `sent` is the caller's
        // list: an id it carried past the bound is still refused here.
        if !is_valid_personal_product_id(&outcome.product_id) {
            return Err(PersonalStateReplyError::Entry {
                index,
                field: PersonalStateField::ProductId,
            });
        }
        check_product(index, &outcome.product_id, &seen, sent)?;
        seen.push(&outcome.product_id);
        if [outcome.code.as_deref(), outcome.message.as_deref()]
            .into_iter()
            .flatten()
            .any(|t| t.len() > MAX_PERSONAL_OUTCOME_TEXT_BYTES)
        {
            return Err(PersonalStateReplyError::OutcomeText { index });
        }
    }
    let code = result.stop_code.as_deref().unwrap_or_default();
    let reason = result.stop_message.as_deref().unwrap_or_default();
    let uncoded = code.is_empty()
        && (!reason.is_empty() || result.stop_retry_after_ms.is_some_and(|ms| ms > 0));
    if uncoded
        || code.len() > MAX_PERSONAL_OUTCOME_TEXT_BYTES
        || reason.len() > MAX_PERSONAL_OUTCOME_TEXT_BYTES
    {
        return Err(PersonalStateReplyError::Stop);
    }
    check_credentials(result.refreshed_credentials.as_deref())
}

/// Checks a reply's refreshed credentials fit the bound.
///
/// # Errors
///
/// Returns [`PersonalStateReplyError::CredentialsTooLong`].
fn check_credentials(credentials: Option<&[u8]>) -> Result<(), PersonalStateReplyError> {
    let limit = usize::try_from(MAX_REFRESHED_CREDENTIAL_BYTES).unwrap_or(usize::MAX);
    if credentials.is_some_and(|c| c.len() > limit) {
        return Err(PersonalStateReplyError::CredentialsTooLong);
    }
    Ok(())
}

/// Reader limits for a message of `bytes`: a traversal budget derived from
/// its size, so a crafted message cannot make decoding loop.
pub(crate) fn reader_options(bytes: &[u8]) -> capnp::message::ReaderOptions {
    let words = (bytes.len() / 8).saturating_add(16);
    let mut opts = capnp::message::ReaderOptions::new();
    opts.traversal_limit_in_words(Some(words));
    opts.nesting_limit(32);
    opts
}

/// Decodes an unpacked single-segment Cap'n Proto message whose root is a
/// `ReadPersonalStateResult`, with a traversal budget derived from the
/// input size. The host decodes replies through the RPC layer; this byte
/// entry point serves the `personal_state_reply` fuzz target and its replay.
///
/// # Arguments
///
/// * `bytes` - The message bytes (untrusted).
///
/// # Returns
///
/// The decoded reply.
///
/// # Errors
///
/// Returns the Cap'n Proto error the framing or the codec reports.
pub fn decode_read_personal_state_bytes(bytes: &[u8]) -> capnp::Result<ReadPersonalStateResult> {
    let reader =
        capnp::serialize::read_message(&mut std::io::Cursor::new(bytes), reader_options(bytes))?;
    crate::read_read_personal_state_result(
        reader.get_root::<crate::plugin_capnp::read_personal_state_result::Reader<'_>>()?,
    )
}

/// Encodes `result` as an unpacked single-segment Cap'n Proto message, the
/// inverse of [`decode_read_personal_state_bytes`].
///
/// # Arguments
///
/// * `result` - The reply to encode.
///
/// # Returns
///
/// The message bytes.
///
/// # Errors
///
/// Returns the Cap'n Proto error the builder reports.
pub fn encode_read_personal_state_bytes(
    result: &ReadPersonalStateResult,
) -> capnp::Result<Vec<u8>> {
    let mut message = capnp::message::Builder::new_default();
    crate::write_read_personal_state_result(
        message.init_root::<crate::plugin_capnp::read_personal_state_result::Builder<'_>>(),
        result,
    )?;
    Ok(capnp::serialize::write_message_to_words(&message))
}

/// Decodes an unpacked single-segment Cap'n Proto message whose root is a
/// `WritePersonalStateResult`, as [`decode_read_personal_state_bytes`] does.
///
/// # Arguments
///
/// * `bytes` - The message bytes (untrusted).
///
/// # Returns
///
/// The decoded reply.
///
/// # Errors
///
/// Returns the Cap'n Proto error the framing or the codec reports.
pub fn decode_write_personal_state_bytes(bytes: &[u8]) -> capnp::Result<WritePersonalStateResult> {
    let reader =
        capnp::serialize::read_message(&mut std::io::Cursor::new(bytes), reader_options(bytes))?;
    crate::read_write_personal_state_result(
        reader.get_root::<crate::plugin_capnp::write_personal_state_result::Reader<'_>>()?,
    )
}

/// Encodes `result` as an unpacked single-segment Cap'n Proto message, the
/// inverse of [`decode_write_personal_state_bytes`].
///
/// # Arguments
///
/// * `result` - The reply to encode.
///
/// # Returns
///
/// The message bytes.
///
/// # Errors
///
/// Returns the Cap'n Proto error the builder reports.
pub fn encode_write_personal_state_bytes(
    result: &WritePersonalStateResult,
) -> capnp::Result<Vec<u8>> {
    let mut message = capnp::message::Builder::new_default();
    crate::write_write_personal_state_result(
        message.init_root::<crate::plugin_capnp::write_personal_state_result::Builder<'_>>(),
        result,
    )?;
    Ok(capnp::serialize::write_message_to_words(&message))
}

/// The reply rules, one refusal at a time, and the codec round trip.
#[cfg(test)]
#[allow(clippy::missing_panics_doc, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::{FinishedState, PersonalWriteOutcome, PersonalWriteStatus};

    /// A well-formed entry for `id` with every field set.
    fn entry(id: &str) -> PersonalStateEntry {
        PersonalStateEntry {
            product_id: id.into(),
            position_ms: Some(61_000),
            position_changed_at_unix_ms: Some(1_765_000_000_000),
            runtime_ms: Some(36_000_000),
            finished: FinishedState::Unfinished,
            rating_overall: Some(4),
            rating_performance: Some(5),
            rating_story: Some(3),
            review_title: Some("Loved it".into()),
            review_text: Some("Line one.\nLine two.".into()),
            ..PersonalStateEntry::default()
        }
    }

    /// A last-page read reply carrying `entries`.
    fn read(entries: Vec<PersonalStateEntry>) -> ReadPersonalStateResult {
        ReadPersonalStateResult {
            entries,
            ..ReadPersonalStateResult::default()
        }
    }

    /// A reply inside every bound validates and survives encode and decode.
    #[test]
    fn a_well_formed_read_reply_passes_and_round_trips() {
        let reply = read(vec![entry("B0A"), entry("B0B")]);
        let asked = vec!["B0A".to_owned(), "B0B".to_owned(), "B0C".to_owned()];
        assert_eq!(validate_read_personal_state(&reply, &asked, ""), Ok(()));
        let bytes = encode_read_personal_state_bytes(&reply).expect("encode");
        assert_eq!(
            decode_read_personal_state_bytes(&bytes).expect("decode"),
            reply
        );
    }

    /// Reading dates, rating steps and store references have bounds of
    /// their own.
    #[test]
    fn reading_fields_are_bounded() {
        let asked = vec!["B0A".to_owned()];
        let mut ok = entry("B0A");
        ok.rating_steps = Some(9);
        ok.reading_status = crate::ReadingStatus::Read;
        ok.started_on = Some("2024-02-29".into());
        ok.finished_on = Some("2024-03-01".into());
        ok.store_ref = Some("12345".into());
        assert_eq!(
            validate_read_personal_state(&read(vec![ok.clone()]), &asked, ""),
            Ok(())
        );
        let fault = |e: PersonalStateEntry| match validate_read_personal_state(
            &read(vec![e]),
            &asked,
            "",
        ) {
            Err(PersonalStateReplyError::Entry { field, .. }) => Some(field),
            _ => None,
        };
        let mut steps = ok.clone();
        steps.rating_steps = Some(MAX_RATING_STEPS + 1);
        assert_eq!(fault(steps), Some(PersonalStateField::Rating));
        for day in [
            "2023-02-29",
            "2024-13-01",
            "2024-1-01",
            "0999-01-01",
            "2024-04-31",
            "２０２４-01-01",
        ] {
            let mut bad = ok.clone();
            bad.finished_on = Some(day.into());
            assert_eq!(fault(bad), Some(PersonalStateField::ReadingDate), "{day}");
        }
        let mut long_ref = ok.clone();
        long_ref.store_ref = Some("9".repeat(MAX_PERSONAL_STORE_REF_BYTES + 1));
        assert_eq!(fault(long_ref), Some(PersonalStateField::StoreRef));
        let mut control_ref = ok;
        control_ref.store_ref = Some("1\n2".into());
        assert_eq!(fault(control_ref), Some(PersonalStateField::StoreRef));
        assert!(is_valid_reading_day("2000-02-29"));
        assert!(!is_valid_reading_day("1900-02-29"));
        assert!(!is_valid_reading_day("2024-01-00"));
        assert!(any_personal_field(&PersonalFields {
            reading_dates: true,
            ..PersonalFields::default()
        }));
        assert!(!any_personal_field(&PersonalFields::default()));
    }

    /// Each read rule refuses the reply that breaks it, naming the item.
    #[test]
    fn read_replies_break_each_rule() {
        let asked = vec!["B0A".to_owned()];
        let unasked = read(vec![entry("B0Z")]);
        assert_eq!(
            validate_read_personal_state(&unasked, &asked, ""),
            Err(PersonalStateReplyError::Unasked { index: 0 })
        );
        let twice = read(vec![entry("B0A"), entry("B0A")]);
        assert_eq!(
            validate_read_personal_state(&twice, &[], ""),
            Err(PersonalStateReplyError::Duplicate { index: 1 })
        );
        let mut stars = entry("B0A");
        stars.rating_story = Some(6);
        assert_eq!(
            validate_read_personal_state(&read(vec![stars]), &asked, ""),
            Err(PersonalStateReplyError::Entry {
                index: 0,
                field: PersonalStateField::Rating
            })
        );
        let mut long = entry("B0A");
        long.position_ms = Some(MAX_PERSONAL_TIMELINE_MS + 1);
        assert!(validate_read_personal_state(&read(vec![long]), &asked, "").is_err());
        let mut text = entry("B0A");
        text.review_text = Some("x".repeat(MAX_REVIEW_TEXT_BYTES + 1));
        assert!(validate_read_personal_state(&read(vec![text]), &asked, "").is_err());
        let mut nul = entry("B0A");
        nul.review_text = Some("a\u{0}b".into());
        assert!(validate_read_personal_state(&read(vec![nul]), &asked, "").is_err());
        let mut title = entry("B0A");
        title.review_title = Some("a\nb".into());
        assert!(validate_read_personal_state(&read(vec![title]), &asked, "").is_err());
        let blank = read(vec![entry("")]);
        assert!(validate_read_personal_state(&blank, &[], "").is_err());
        let many = read(
            (0..=MAX_PERSONAL_STATE_BATCH)
                .map(|i| entry(&i.to_string()))
                .collect(),
        );
        assert!(matches!(
            validate_read_personal_state(&many, &[], ""),
            Err(PersonalStateReplyError::TooMany { .. })
        ));
        let mut looped = read(vec![]);
        looped.next_cursor = "p2".into();
        assert_eq!(
            validate_read_personal_state(&looped, &[], "p2"),
            Err(PersonalStateReplyError::CursorRepeats)
        );
        let mut token = read(vec![]);
        token.sync_token = "t".repeat(usize::try_from(MAX_SCAN_CURSOR_BYTES).expect("fits") + 1);
        assert_eq!(
            validate_read_personal_state(&token, &[], ""),
            Err(PersonalStateReplyError::CursorTooLong)
        );
        let mut creds = read(vec![]);
        creds.refreshed_credentials = Some(vec![
            0;
            usize::try_from(MAX_REFRESHED_CREDENTIAL_BYTES)
                .expect("fits")
                + 1
        ]);
        assert_eq!(
            validate_read_personal_state(&creds, &[], ""),
            Err(PersonalStateReplyError::CredentialsTooLong)
        );
    }

    /// An outcome for `id` with `status` and no code or message.
    fn outcome(id: &str, status: PersonalWriteStatus) -> PersonalWriteOutcome {
        PersonalWriteOutcome {
            product_id: id.into(),
            status,
            code: None,
            message: None,
        }
    }

    /// Write outcomes name only sent, valid products, each once.
    #[test]
    fn write_replies_name_only_sent_products_once() {
        let sent = vec!["B0A".to_owned(), "B0B".to_owned()];
        let ok = WritePersonalStateResult {
            outcomes: vec![
                outcome("B0A", PersonalWriteStatus::Applied),
                outcome("B0B", PersonalWriteStatus::Refused),
            ],
            ..WritePersonalStateResult::default()
        };
        assert_eq!(validate_write_personal_state(&ok, &sent), Ok(()));
        let bytes = encode_write_personal_state_bytes(&ok).expect("encode");
        assert_eq!(
            decode_write_personal_state_bytes(&bytes).expect("decode"),
            ok
        );
        let stray = WritePersonalStateResult {
            outcomes: vec![outcome("B0Z", PersonalWriteStatus::Applied)],
            ..WritePersonalStateResult::default()
        };
        assert_eq!(
            validate_write_personal_state(&stray, &sent),
            Err(PersonalStateReplyError::Unasked { index: 0 })
        );
        assert!(validate_write_personal_state(&stray, &[]).is_err());
        let twice = WritePersonalStateResult {
            outcomes: vec![
                outcome("B0A", PersonalWriteStatus::Applied),
                outcome("B0A", PersonalWriteStatus::Failed),
            ],
            ..WritePersonalStateResult::default()
        };
        assert_eq!(
            validate_write_personal_state(&twice, &sent),
            Err(PersonalStateReplyError::Duplicate { index: 1 })
        );
        let stopped = |code: Option<&str>, message: Option<&str>, wait: Option<u64>| {
            let reply = WritePersonalStateResult {
                stop_code: code.map(str::to_owned),
                stop_message: message.map(str::to_owned),
                stop_retry_after_ms: wait,
                ..WritePersonalStateResult::default()
            };
            validate_write_personal_state(&reply, &sent)
        };
        let wordiest = "x".repeat(MAX_PERSONAL_OUTCOME_TEXT_BYTES);
        let stop = Err(PersonalStateReplyError::Stop);
        assert_eq!(
            stopped(Some("rate_limited"), Some(&wordiest), Some(1)),
            Ok(())
        );
        assert_eq!(stopped(None, None, Some(0)), Ok(()), "no wait is no stop");
        assert_eq!(stopped(None, None, Some(1)), stop, "a wait without a code");
        assert_eq!(stopped(None, Some("why"), None), stop);
        assert_eq!(stopped(Some(&format!("{wordiest}x")), None, None), stop);
        assert_eq!(
            stopped(Some("rate_limited"), Some(&format!("{wordiest}x")), None),
            stop
        );
        let mut wordy = outcome("B0A", PersonalWriteStatus::Refused);
        wordy.message = Some("m".repeat(MAX_PERSONAL_OUTCOME_TEXT_BYTES + 1));
        let wordy = WritePersonalStateResult {
            outcomes: vec![wordy],
            ..WritePersonalStateResult::default()
        };
        assert_eq!(
            validate_write_personal_state(&wordy, &sent),
            Err(PersonalStateReplyError::OutcomeText { index: 0 })
        );
        let long = "B".repeat(MAX_PERSONAL_PRODUCT_ID_BYTES + 1);
        let echoed = WritePersonalStateResult {
            outcomes: vec![outcome(&long, PersonalWriteStatus::Applied)],
            ..WritePersonalStateResult::default()
        };
        assert_eq!(
            validate_write_personal_state(&echoed, std::slice::from_ref(&long)),
            Err(PersonalStateReplyError::Entry {
                index: 0,
                field: PersonalStateField::ProductId,
            }),
            "an id past the bound is refused even when it was sent"
        );
    }

    /// A refusal reaches the caller as `invalid_params` carrying its text.
    #[test]
    fn errors_become_invalid_params_with_their_message() {
        let err: PluginError = PersonalStateReplyError::CursorRepeats.into();
        assert!(err.message.contains("repeats"));
    }

    /// Every refusal's message names the rule and the item that broke it.
    #[test]
    fn every_refusal_names_what_broke() {
        let fields = [
            PersonalStateField::ProductId,
            PersonalStateField::Timeline,
            PersonalStateField::Rating,
            PersonalStateField::ReviewTitle,
            PersonalStateField::ReviewText,
        ];
        for field in fields {
            let text = PersonalStateReplyError::Entry { index: 2, field }.to_string();
            assert!(
                text.contains("entry 2") && text.contains(field.as_str()),
                "{text}"
            );
        }
        let cases = [
            (PersonalStateReplyError::TooMany { count: 51 }, "51 items"),
            (PersonalStateReplyError::Unasked { index: 1 }, "not asked"),
            (PersonalStateReplyError::Duplicate { index: 3 }, "repeats"),
            (
                PersonalStateReplyError::OutcomeText { index: 0 },
                "over-long",
            ),
            (PersonalStateReplyError::CursorTooLong, "sync token"),
            (PersonalStateReplyError::CursorRepeats, "nextCursor"),
            (PersonalStateReplyError::CredentialsTooLong, "credentials"),
        ];
        for (err, words) in cases {
            assert!(err.to_string().contains(words), "{err}");
        }
    }
}
