//! Validation of one `ContentSource.listReviews` reply before the host
//! shows it.
//!
//! The reply is bytes a jailed storefront guest produced, so the host checks
//! it here, sans-IO, against the page it asked for and the schema's bounds.
//! The `customer_reviews` fuzz target drives this function
//! (`fuzz/oracles/customer_reviews.rs`) with the same code the host runs.

use crate::{CustomerReview, CustomerReviews, PluginError, MAX_STAR_RATING};

/// Most reviews one page may carry (schema `maxCustomerReviews`).
pub const MAX_CUSTOMER_REVIEWS: usize = crate::plugin_capnp::MAX_CUSTOMER_REVIEWS as usize;

/// Longest text of one review in bytes (schema
/// `maxCustomerReviewTextBytes`).
pub const MAX_CUSTOMER_REVIEW_TEXT_BYTES: usize =
    crate::plugin_capnp::MAX_CUSTOMER_REVIEW_TEXT_BYTES as usize;

/// Longest id, headline, writer's name or date of one review in bytes
/// (schema `maxCustomerReviewFieldBytes`).
pub const MAX_CUSTOMER_REVIEW_FIELD_BYTES: usize =
    crate::plugin_capnp::MAX_CUSTOMER_REVIEW_FIELD_BYTES as usize;

/// Why the host refused a page of customer reviews; nothing from a refused
/// reply is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CustomerReviewsError {
    /// The page carried more reviews than the host asked for, or than
    /// `maxCustomerReviews`.
    TooManyReviews {
        /// Reviews the reply carried.
        count: usize,
        /// Most the host accepts for this request.
        most: usize,
    },
    /// `nextPage` did not move past the page asked for, so following it
    /// could loop.
    NextPageBehind {
        /// The page the host asked for (1-based).
        asked: u32,
        /// The page the reply named next.
        next: u32,
    },
    /// A review had no text, or more than `maxCustomerReviewTextBytes`.
    Body,
    /// A review's id, headline, writer or date was over
    /// `maxCustomerReviewFieldBytes`.
    Field,
    /// A review gave more than five stars.
    Stars,
}

impl std::fmt::Display for CustomerReviewsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooManyReviews { count, most } => {
                write!(f, "review page carries {count} reviews, at most {most}")
            }
            Self::NextPageBehind { asked, next } => {
                write!(f, "review page names page {next} next after page {asked}")
            }
            Self::Body => f.write_str("a review's text is empty or too long"),
            Self::Field => f.write_str("a review's id, title, author or date is too long"),
            Self::Stars => f.write_str("a review gives more than five stars"),
        }
    }
}

impl std::error::Error for CustomerReviewsError {}

impl From<CustomerReviewsError> for PluginError {
    fn from(err: CustomerReviewsError) -> Self {
        Self::invalid_params(err.to_string())
    }
}

/// Checks one review against the schema's bounds.
///
/// # Errors
///
/// Returns the first bound the review breaks.
fn check_review(review: &CustomerReview) -> Result<(), CustomerReviewsError> {
    if review.body.trim().is_empty() || review.body.len() > MAX_CUSTOMER_REVIEW_TEXT_BYTES {
        return Err(CustomerReviewsError::Body);
    }
    let short = [
        &review.review_id,
        &review.title,
        &review.author_name,
        &review.submitted_at,
    ];
    if short
        .into_iter()
        .flatten()
        .any(|text| text.len() > MAX_CUSTOMER_REVIEW_FIELD_BYTES)
    {
        return Err(CustomerReviewsError::Field);
    }
    let stars = [
        review.rating_overall,
        review.rating_performance,
        review.rating_story,
    ];
    if stars.into_iter().flatten().any(|n| n > MAX_STAR_RATING) {
        return Err(CustomerReviewsError::Stars);
    }
    Ok(())
}

/// Checks one page of customer reviews against the page the host asked for.
///
/// # Arguments
///
/// * `reply` - The decoded reply (untrusted).
/// * `page` - The page the host asked for (1-based; 0 is read as 1).
/// * `limit` - The page size the host asked for; 0 means
///   `maxCustomerReviews`.
///
/// # Errors
///
/// Returns the first rule the reply breaks.
pub fn validate_customer_reviews(
    reply: &CustomerReviews,
    page: u32,
    limit: u32,
) -> Result<(), CustomerReviewsError> {
    let most = if limit == 0 {
        MAX_CUSTOMER_REVIEWS
    } else {
        usize::try_from(limit).map_or(MAX_CUSTOMER_REVIEWS, |n| n.min(MAX_CUSTOMER_REVIEWS))
    };
    if reply.reviews.len() > most {
        return Err(CustomerReviewsError::TooManyReviews {
            count: reply.reviews.len(),
            most,
        });
    }
    let asked = page.max(1);
    if let Some(next) = reply.next_page.filter(|n| *n != 0) {
        if next <= asked {
            return Err(CustomerReviewsError::NextPageBehind { asked, next });
        }
    }
    reply.reviews.iter().try_for_each(check_review)
}

/// Decodes an unpacked single-segment Cap'n Proto message whose root is a
/// `CustomerReviews`, with a traversal budget derived from the input size.
///
/// The host decodes replies through the RPC layer; this byte entry point
/// serves the `customer_reviews` fuzz target and its corpus replay.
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
pub fn decode_customer_reviews_bytes(bytes: &[u8]) -> capnp::Result<CustomerReviews> {
    let words = (bytes.len() / 8).saturating_add(16);
    let mut opts = capnp::message::ReaderOptions::new();
    opts.traversal_limit_in_words(Some(words));
    opts.nesting_limit(32);
    let reader = capnp::serialize::read_message(&mut std::io::Cursor::new(bytes), opts)?;
    crate::read_customer_reviews(
        reader.get_root::<crate::plugin_capnp::customer_reviews::Reader<'_>>()?,
    )
}

/// Encodes `reply` as an unpacked single-segment Cap'n Proto message, the
/// inverse of [`decode_customer_reviews_bytes`].
///
/// # Arguments
///
/// * `reply` - The reply to encode.
///
/// # Returns
///
/// The message bytes.
///
/// # Errors
///
/// Returns the Cap'n Proto error the builder reports.
pub fn encode_customer_reviews_bytes(reply: &CustomerReviews) -> capnp::Result<Vec<u8>> {
    let mut message = capnp::message::Builder::new_default();
    crate::write_customer_reviews(
        message.init_root::<crate::plugin_capnp::customer_reviews::Builder<'_>>(),
        reply,
    )?;
    Ok(capnp::serialize::write_message_to_words(&message))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn review() -> CustomerReview {
        CustomerReview {
            review_id: Some("R1".into()),
            title: Some("t".repeat(MAX_CUSTOMER_REVIEW_FIELD_BYTES)),
            body: "b".repeat(MAX_CUSTOMER_REVIEW_TEXT_BYTES),
            author_name: Some("Dana".into()),
            rating_overall: Some(5),
            rating_performance: None,
            rating_story: Some(1),
            submitted_at: Some("2026-02-11".into()),
        }
    }

    fn page(count: usize) -> CustomerReviews {
        CustomerReviews {
            reviews: vec![review(); count],
            next_page: Some(3),
        }
    }

    /// A page exactly at each bound is accepted.
    ///
    /// # Panics
    ///
    /// Panics if a page at a bound is refused.
    #[test]
    fn accepts_a_page_at_every_bound() {
        assert_eq!(validate_customer_reviews(&page(10), 2, 10), Ok(()));
        let most = MAX_CUSTOMER_REVIEWS;
        assert_eq!(validate_customer_reviews(&page(most), 0, 0), Ok(()));
        assert_eq!(
            validate_customer_reviews(&CustomerReviews::default(), 9, 10),
            Ok(())
        );
    }

    /// Every rule is refused with the error that names it.
    ///
    /// # Panics
    ///
    /// Panics if a broken page is accepted or gets another rule's error.
    #[test]
    fn refuses_each_broken_rule() {
        assert_eq!(
            validate_customer_reviews(&page(11), 1, 10),
            Err(CustomerReviewsError::TooManyReviews {
                count: 11,
                most: 10
            })
        );
        assert!(validate_customer_reviews(&page(MAX_CUSTOMER_REVIEWS + 1), 1, u32::MAX).is_err());
        assert_eq!(
            validate_customer_reviews(&page(1), 3, 10),
            Err(CustomerReviewsError::NextPageBehind { asked: 3, next: 3 })
        );
        let broken = |edit: fn(&mut CustomerReview)| {
            let mut reply = page(2);
            edit(&mut reply.reviews[1]);
            validate_customer_reviews(&reply, 1, 10)
        };
        assert_eq!(
            broken(|r| r.body = " ".into()),
            Err(CustomerReviewsError::Body)
        );
        assert_eq!(
            broken(|r| r.body.push('b')),
            Err(CustomerReviewsError::Body)
        );
        assert_eq!(
            broken(|r| r.title.as_mut().unwrap().push('t')),
            Err(CustomerReviewsError::Field)
        );
        assert_eq!(
            broken(|r| r.rating_story = Some(6)),
            Err(CustomerReviewsError::Stars)
        );
        let err: PluginError = CustomerReviewsError::Stars.into();
        assert!(err.to_string().contains("five stars"));
    }

    /// A page survives encoding and decoding, and short bytes are refused.
    ///
    /// # Panics
    ///
    /// Panics if the page changes or the short bytes decode.
    #[test]
    fn a_reply_round_trips_through_bytes() {
        let reply = page(2);
        let encoded = encode_customer_reviews_bytes(&reply).unwrap();
        assert_eq!(decode_customer_reviews_bytes(&encoded).unwrap(), reply);
        assert!(decode_customer_reviews_bytes(b"short").is_err());
    }
}
