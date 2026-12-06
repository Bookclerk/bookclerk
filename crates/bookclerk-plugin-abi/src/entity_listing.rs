//! Validation of one `ContentSource.listSeries` / `listContributor` reply
//! before the host pools its books or stores the entity's profile.
//!
//! The reply is bytes a jailed storefront guest produced, so the host checks
//! it here, sans-IO, against the page it asked for and the bounds below. The
//! `entity_listing` fuzz target drives this function
//! (`fuzz/oracles/entity_listing.rs`) with the same code the host runs.

use crate::{EntityListing, EntityProfile, PluginError};

/// Most books one page of an entity listing may carry, whatever page size
/// the host asked for.
pub const MAX_ENTITY_PAGE: usize = 100;

/// Longest profile name in bytes.
pub const MAX_ENTITY_NAME_BYTES: usize = 512;

/// Longest profile description (a series blurb or a biography) in bytes.
pub const MAX_ENTITY_DESCRIPTION_BYTES: usize = 64 * 1024;

/// Longest profile URL (image or page) in bytes.
pub const MAX_ENTITY_URL_BYTES: usize = 2048;

/// The profile field that broke a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileField {
    /// `name` was over [`MAX_ENTITY_NAME_BYTES`].
    Name,
    /// `description` was over [`MAX_ENTITY_DESCRIPTION_BYTES`].
    Description,
    /// `imageUrl` was over [`MAX_ENTITY_URL_BYTES`] or not `https://`.
    ImageUrl,
    /// `url` was over [`MAX_ENTITY_URL_BYTES`] or not `https://`.
    Url,
}

impl ProfileField {
    /// The field's wire name, for messages.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Description => "description",
            Self::ImageUrl => "imageUrl",
            Self::Url => "url",
        }
    }
}

/// Why the host refused an entity listing; nothing from a refused reply is
/// pooled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntityListingError {
    /// The page carried more books than the host asked for, or than
    /// [`MAX_ENTITY_PAGE`].
    TooManyHits {
        /// Books the reply carried.
        count: usize,
        /// Most the host accepts for this request.
        most: usize,
    },
    /// The reply said the id is unknown but still carried books.
    HitsWhenNotFound,
    /// `nextPage` did not move past the page asked for, so following it
    /// could loop.
    NextPageBehind {
        /// The page the host asked for (1-based).
        asked: u32,
        /// The page the reply named next.
        next: u32,
    },
    /// A profile field broke a bound.
    Profile(ProfileField),
}

impl std::fmt::Display for EntityListingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooManyHits { count, most } => {
                write!(f, "entity listing carries {count} books, at most {most}")
            }
            Self::HitsWhenNotFound => f.write_str("entity listing is not found but has books"),
            Self::NextPageBehind { asked, next } => write!(
                f,
                "entity listing names page {next} next after page {asked}"
            ),
            Self::Profile(field) => {
                write!(f, "entity profile has an invalid {}", field.as_str())
            }
        }
    }
}

impl std::error::Error for EntityListingError {}

impl From<EntityListingError> for PluginError {
    fn from(err: EntityListingError) -> Self {
        Self::invalid_params(err.to_string())
    }
}

/// Whether an optional profile URL is acceptable: absent, or `https://` and
/// within [`MAX_ENTITY_URL_BYTES`].
fn url_ok(url: Option<&str>) -> bool {
    url.is_none_or(|url| url.len() <= MAX_ENTITY_URL_BYTES && url.starts_with("https://"))
}

/// The first profile field out of bounds, if any.
fn profile_fault(profile: &EntityProfile) -> Option<ProfileField> {
    if profile
        .name
        .as_deref()
        .is_some_and(|n| n.len() > MAX_ENTITY_NAME_BYTES)
    {
        return Some(ProfileField::Name);
    }
    if profile
        .description
        .as_deref()
        .is_some_and(|d| d.len() > MAX_ENTITY_DESCRIPTION_BYTES)
    {
        return Some(ProfileField::Description);
    }
    if !url_ok(profile.image_url.as_deref()) {
        return Some(ProfileField::ImageUrl);
    }
    if !url_ok(profile.url.as_deref()) {
        return Some(ProfileField::Url);
    }
    None
}

/// Checks one entity listing against the page the host asked for.
///
/// The books themselves are checked by the same rules as any catalog hit
/// when the host pools them; this checks the page around them.
///
/// # Arguments
///
/// * `listing` - The decoded reply (untrusted).
/// * `page` - The page the host asked for (1-based; 0 is read as 1).
/// * `limit` - The page size the host asked for; 0 means
///   [`MAX_ENTITY_PAGE`].
///
/// # Errors
///
/// Returns the first rule the reply breaks.
pub fn validate_entity_listing(
    listing: &EntityListing,
    page: u32,
    limit: u32,
) -> Result<(), EntityListingError> {
    let asked = usize::try_from(limit).unwrap_or(usize::MAX);
    let most = if asked == 0 {
        MAX_ENTITY_PAGE
    } else {
        asked.min(MAX_ENTITY_PAGE)
    };
    if listing.hits.len() > most {
        return Err(EntityListingError::TooManyHits {
            count: listing.hits.len(),
            most,
        });
    }
    if !listing.found && !listing.hits.is_empty() {
        return Err(EntityListingError::HitsWhenNotFound);
    }
    let asked_page = page.max(1);
    if let Some(next) = listing.next_page.filter(|n| *n != 0) {
        if next <= asked_page {
            return Err(EntityListingError::NextPageBehind {
                asked: asked_page,
                next,
            });
        }
    }
    if let Some(field) = profile_fault(&listing.profile) {
        return Err(EntityListingError::Profile(field));
    }
    Ok(())
}

/// Decodes an unpacked single-segment Cap'n Proto message whose root is an
/// `EntityListing`, with a traversal budget derived from the input size.
///
/// The host decodes replies through the RPC layer; this byte entry point
/// serves the `entity_listing` fuzz target and its corpus replay.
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
pub fn decode_entity_listing_bytes(bytes: &[u8]) -> capnp::Result<EntityListing> {
    let words = (bytes.len() / 8).saturating_add(16);
    let mut opts = capnp::message::ReaderOptions::new();
    opts.traversal_limit_in_words(Some(words));
    opts.nesting_limit(32);
    let reader = capnp::serialize::read_message(&mut std::io::Cursor::new(bytes), opts)?;
    crate::read_entity_listing(
        reader.get_root::<crate::plugin_capnp::entity_listing::Reader<'_>>()?,
    )
}

/// Encodes `listing` as an unpacked single-segment Cap'n Proto message, the
/// inverse of [`decode_entity_listing_bytes`].
///
/// # Arguments
///
/// * `listing` - The reply to encode.
///
/// # Returns
///
/// The message bytes.
///
/// # Errors
///
/// Returns the Cap'n Proto error the builder reports.
pub fn encode_entity_listing_bytes(listing: &EntityListing) -> capnp::Result<Vec<u8>> {
    let mut message = capnp::message::Builder::new_default();
    crate::write_entity_listing(
        message.init_root::<crate::plugin_capnp::entity_listing::Builder<'_>>(),
        listing,
    )?;
    Ok(capnp::serialize::write_message_to_words(&message))
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::*;
    use crate::CatalogHit;

    fn page(hits: usize) -> EntityListing {
        EntityListing {
            found: true,
            profile: EntityProfile {
                name: Some("Saga".into()),
                description: Some("x".repeat(MAX_ENTITY_DESCRIPTION_BYTES)),
                image_url: Some("https://img.example/a.jpg".into()),
                url: None,
            },
            hits: vec![CatalogHit::default(); hits],
            next_page: Some(2),
            total: Some(40),
        }
    }

    #[test]
    fn accepts_a_page_at_every_bound() {
        assert_eq!(validate_entity_listing(&page(20), 1, 20), Ok(()));
        assert_eq!(
            validate_entity_listing(&page(MAX_ENTITY_PAGE), 0, 0),
            Ok(())
        );
        let last = EntityListing {
            next_page: None,
            ..page(3)
        };
        assert_eq!(validate_entity_listing(&last, 7, 20), Ok(()));
        assert_eq!(
            validate_entity_listing(&EntityListing::default(), 1, 20),
            Ok(())
        );
    }

    #[test]
    fn refuses_each_broken_rule() {
        assert_eq!(
            validate_entity_listing(&page(21), 1, 20),
            Err(EntityListingError::TooManyHits {
                count: 21,
                most: 20
            })
        );
        assert!(validate_entity_listing(&page(MAX_ENTITY_PAGE + 1), 1, 0).is_err());
        let lost = EntityListing {
            found: false,
            ..page(1)
        };
        assert_eq!(
            validate_entity_listing(&lost, 1, 20),
            Err(EntityListingError::HitsWhenNotFound)
        );
        assert_eq!(
            validate_entity_listing(&page(1), 2, 20),
            Err(EntityListingError::NextPageBehind { asked: 2, next: 2 })
        );
        let mut bad = page(1);
        bad.profile.image_url = Some("http://img.example/a.jpg".into());
        assert_eq!(
            validate_entity_listing(&bad, 1, 20),
            Err(EntityListingError::Profile(ProfileField::ImageUrl))
        );
        let mut long = page(1);
        long.profile.description = Some("x".repeat(MAX_ENTITY_DESCRIPTION_BYTES + 1));
        assert_eq!(
            validate_entity_listing(&long, 1, 20),
            Err(EntityListingError::Profile(ProfileField::Description))
        );
        let mut named = page(1);
        named.profile.name = Some("n".repeat(MAX_ENTITY_NAME_BYTES + 1));
        assert!(validate_entity_listing(&named, 1, 20).is_err());
        let mut linked = page(1);
        linked.profile.url = Some(format!("https://{}", "a".repeat(MAX_ENTITY_URL_BYTES)));
        assert_eq!(
            validate_entity_listing(&linked, 1, 20),
            Err(EntityListingError::Profile(ProfileField::Url))
        );
        let err: PluginError = EntityListingError::HitsWhenNotFound.into();
        assert!(err.to_string().contains("not found"));
    }

    #[test]
    fn a_reply_round_trips_through_bytes() {
        let listing = page(2);
        let bytes = encode_entity_listing_bytes(&listing).expect("encode");
        assert_eq!(
            decode_entity_listing_bytes(&bytes).expect("decode"),
            listing
        );
        assert!(decode_entity_listing_bytes(b"short").is_err());
    }
}
