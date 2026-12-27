//! Validation of `MetadataProvider.editions` replies before the host records
//! a work or its editions from them.
//!
//! The reply is bytes a jailed metadata guest produced, so the host checks
//! it here, sans-IO, against the request it answers and the bounds below.
//! The `metadata_editions_reply` fuzz target drives these functions
//! (`fuzz/oracles/metadata_editions_reply.rs`) with the same code the host
//! runs. Each edition's record is checked again by the resolver's own rules
//! when the host records it.

use crate::{Identifier, MediaKind, MetadataEditions, MetadataEditionsParams, PluginError};

/// Most identifiers one `editions` call asks about.
pub const MAX_METADATA_EDITION_IDS: usize = crate::plugin_capnp::MAX_METADATA_EDITION_IDS as usize;

/// Most editions one group lists.
pub const MAX_METADATA_GROUP_EDITIONS: usize =
    crate::plugin_capnp::MAX_METADATA_GROUP_EDITIONS as usize;

/// Most identifiers in one group's `workIdentifiers` or `otherIdentifiers`.
pub const MAX_METADATA_GROUP_IDENTIFIERS: usize =
    crate::plugin_capnp::MAX_METADATA_GROUP_IDENTIFIERS as usize;

/// Longest marketplace in bytes (`maxIdentifierBytes`).
const MAX_MARKETPLACE_BYTES: usize = crate::plugin_capnp::MAX_IDENTIFIER_BYTES as usize;

/// Longest identifier value in bytes (`maxExternalIdBytes`).
const MAX_VALUE_BYTES: usize = crate::plugin_capnp::MAX_EXTERNAL_ID_BYTES as usize;

/// The part of a group that broke a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditionsField {
    /// `identifier` was not one the host asked about, or repeated an
    /// earlier group's.
    Identifier,
    /// `workIdentifiers` held too many entries or an invalid identifier.
    WorkIdentifiers,
    /// `editions` held too many records.
    EditionCount,
    /// An edition's `mediaKind` was `unspecified` or a carrier the host did
    /// not ask for.
    EditionMediaKind,
    /// An edition carried no identifier, or an invalid one.
    EditionIdentifiers,
    /// An edition's `ratingOverall` was not a finite number (NaN or an
    /// infinity), which no rating scale holds and which never compares
    /// equal to itself.
    EditionRating,
    /// `otherIdentifiers` held too many entries or an invalid identifier.
    OtherIdentifiers,
}

impl EditionsField {
    /// The field's wire name, for error messages.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Identifier => "identifier",
            Self::WorkIdentifiers => "workIdentifiers",
            Self::EditionCount => "editions",
            Self::EditionMediaKind => "editions.mediaKind",
            Self::EditionIdentifiers => "editions.identifiers",
            Self::EditionRating => "editions.ratingOverall",
            Self::OtherIdentifiers => "otherIdentifiers",
        }
    }
}

/// Why the host refused an `editions` reply; nothing from a refused reply
/// is recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditionsReplyError {
    /// The reply carried more groups than identifiers asked about.
    TooManyGroups {
        /// Groups the reply carried.
        count: usize,
        /// Identifiers the host asked about.
        asked: usize,
    },
    /// One group broke a rule.
    Group {
        /// Position of the group in the reply.
        index: usize,
        /// The part that broke it.
        field: EditionsField,
    },
}

impl std::fmt::Display for EditionsReplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooManyGroups { count, asked } => write!(
                f,
                "editions reply carries {count} groups for {asked} identifiers"
            ),
            Self::Group { index, field } => {
                write!(
                    f,
                    "editions group {index} has an invalid {}",
                    field.as_str()
                )
            }
        }
    }
}

impl std::error::Error for EditionsReplyError {}

impl From<EditionsReplyError> for PluginError {
    fn from(err: EditionsReplyError) -> Self {
        Self::invalid_params(err.to_string())
    }
}

/// Whether `id` has a value of 1 to `maxExternalIdBytes` bytes with no
/// control characters.
pub(crate) fn identifier_ok(id: &Identifier) -> bool {
    let value = id.value.trim();
    (1..=MAX_VALUE_BYTES).contains(&value.len())
        && !value.chars().any(char::is_control)
        && id
            .marketplace
            .as_deref()
            .is_none_or(|m| m.len() <= MAX_MARKETPLACE_BYTES && !m.chars().any(char::is_control))
}

/// Whether every identifier in `ids` is valid and there are few enough.
fn identifiers_ok(ids: &[Identifier]) -> bool {
    ids.len() <= MAX_METADATA_GROUP_IDENTIFIERS && ids.iter().all(identifier_ok)
}

/// Checks one `editions` reply against the request it answers.
///
/// # Arguments
///
/// * `reply` - The decoded reply (untrusted).
/// * `params` - The request the host sent.
///
/// # Errors
///
/// Returns the first rule the reply breaks: more groups than identifiers
/// asked about, a group naming an identifier the host did not ask about or
/// one an earlier group already answered, too many editions or
/// identifiers, an invalid identifier, an edition with no identifier or in
/// a carrier the host did not ask for, or an edition whose rating is not a
/// finite number.
pub fn validate_metadata_editions(
    reply: &MetadataEditions,
    params: &MetadataEditionsParams,
) -> Result<(), EditionsReplyError> {
    if reply.groups.len() > params.identifiers.len() {
        return Err(EditionsReplyError::TooManyGroups {
            count: reply.groups.len(),
            asked: params.identifiers.len(),
        });
    }
    let mut answered: Vec<&Identifier> = Vec::with_capacity(reply.groups.len());
    for (index, group) in reply.groups.iter().enumerate() {
        let fail = |field| Err(EditionsReplyError::Group { index, field });
        if !params.identifiers.contains(&group.identifier) || answered.contains(&&group.identifier)
        {
            return fail(EditionsField::Identifier);
        }
        answered.push(&group.identifier);
        if !identifiers_ok(&group.work_identifiers) {
            return fail(EditionsField::WorkIdentifiers);
        }
        if group.editions.len() > MAX_METADATA_GROUP_EDITIONS {
            return fail(EditionsField::EditionCount);
        }
        for edition in &group.editions {
            let wanted =
                params.media_kinds.is_empty() || params.media_kinds.contains(&edition.media_kind);
            if edition.media_kind == MediaKind::Unspecified || !wanted {
                return fail(EditionsField::EditionMediaKind);
            }
            if edition.identifiers.is_empty() || !identifiers_ok(&edition.identifiers) {
                return fail(EditionsField::EditionIdentifiers);
            }
            if edition
                .rating_overall
                .is_some_and(|rating| !rating.is_finite())
            {
                return fail(EditionsField::EditionRating);
            }
        }
        if !identifiers_ok(&group.other_identifiers) {
            return fail(EditionsField::OtherIdentifiers);
        }
    }
    Ok(())
}

/// Reader options for a fuzz input: a traversal budget derived from its size.
fn reader_options(bytes: &[u8]) -> capnp::message::ReaderOptions {
    let words = (bytes.len() / 8).saturating_add(16);
    let mut opts = capnp::message::ReaderOptions::new();
    opts.traversal_limit_in_words(Some(words));
    opts.nesting_limit(32);
    opts
}

/// Decodes an unpacked single-segment Cap'n Proto message whose root is a
/// `MetadataEditions`, with a traversal budget derived from the input size.
///
/// The host decodes replies through the RPC layer; this byte entry point
/// serves the `metadata_editions_reply` fuzz target and its corpus replay.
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
pub fn decode_metadata_editions_bytes(bytes: &[u8]) -> capnp::Result<MetadataEditions> {
    let reader =
        capnp::serialize::read_message(&mut std::io::Cursor::new(bytes), reader_options(bytes))?;
    crate::read_metadata_editions(
        reader.get_root::<crate::plugin_capnp::metadata_editions::Reader<'_>>()?,
    )
}

/// Encodes `reply` as an unpacked single-segment Cap'n Proto message, the
/// inverse of [`decode_metadata_editions_bytes`].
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
pub fn encode_metadata_editions_bytes(reply: &MetadataEditions) -> capnp::Result<Vec<u8>> {
    let mut message = capnp::message::Builder::new_default();
    crate::write_metadata_editions(
        message.init_root::<crate::plugin_capnp::metadata_editions::Builder<'_>>(),
        reply,
    )?;
    Ok(capnp::serialize::write_message_to_words(&message))
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::*;
    use crate::{IdentifierScheme, MetadataEditionGroup, MetadataRecord};

    fn isbn(value: &str) -> Identifier {
        Identifier {
            scheme: IdentifierScheme::Isbn,
            value: value.into(),
            marketplace: None,
        }
    }

    fn params() -> MetadataEditionsParams {
        MetadataEditionsParams {
            identifiers: vec![isbn("9780593135204"), isbn("9780593135211")],
            media_kinds: vec![MediaKind::Audio],
            credential: Default::default(),
        }
    }

    fn audio(value: &str) -> MetadataRecord {
        MetadataRecord {
            title: "Project Hail Mary".into(),
            media_kind: MediaKind::Audio,
            identifiers: vec![isbn(value)],
            ..MetadataRecord::default()
        }
    }

    fn group(asked: &str) -> MetadataEditionGroup {
        MetadataEditionGroup {
            identifier: isbn(asked),
            work_identifiers: vec![Identifier {
                scheme: IdentifierScheme::OpenLibraryWork,
                value: "OL21745884W".into(),
                marketplace: None,
            }],
            editions: vec![audio("9781713630296")],
            other_identifiers: vec![isbn("9780593395561")],
        }
    }

    #[test]
    fn a_reply_answering_asked_identifiers_passes() {
        let reply = MetadataEditions {
            groups: vec![group("9780593135204"), group("9780593135211")],
        };
        assert_eq!(validate_metadata_editions(&reply, &params()), Ok(()));
        assert_eq!(
            validate_metadata_editions(&MetadataEditions::default(), &params()),
            Ok(())
        );
    }

    #[test]
    fn groups_must_answer_distinct_asked_identifiers() {
        let stray = MetadataEditions {
            groups: vec![group("9780000000002")],
        };
        let field = |reply: &MetadataEditions| match validate_metadata_editions(reply, &params()) {
            Err(EditionsReplyError::Group { field, .. }) => Some(field),
            _ => None,
        };
        assert_eq!(field(&stray), Some(EditionsField::Identifier));
        let twice = MetadataEditions {
            groups: vec![group("9780593135204"), group("9780593135204")],
        };
        assert_eq!(field(&twice), Some(EditionsField::Identifier));
        let many = MetadataEditions {
            groups: vec![group("9780593135204"); 3],
        };
        assert!(matches!(
            validate_metadata_editions(&many, &params()),
            Err(EditionsReplyError::TooManyGroups { count: 3, asked: 2 })
        ));
    }

    #[test]
    fn editions_must_be_wanted_carriers_with_identifiers() {
        let check = |edit: &dyn Fn(&mut MetadataEditionGroup)| {
            let mut g = group("9780593135204");
            edit(&mut g);
            match validate_metadata_editions(&MetadataEditions { groups: vec![g] }, &params()) {
                Err(EditionsReplyError::Group { field, .. }) => Some(field),
                _ => None,
            }
        };
        assert_eq!(
            check(&|g| g.editions[0].media_kind = MediaKind::Print),
            Some(EditionsField::EditionMediaKind)
        );
        assert_eq!(
            check(&|g| g.editions[0].media_kind = MediaKind::Unspecified),
            Some(EditionsField::EditionMediaKind)
        );
        assert_eq!(
            check(&|g| g.editions[0].identifiers.clear()),
            Some(EditionsField::EditionIdentifiers)
        );
        assert_eq!(
            check(&|g| g.editions = vec![audio("9781713630296"); MAX_METADATA_GROUP_EDITIONS + 1]),
            Some(EditionsField::EditionCount)
        );
        assert_eq!(
            check(&|g| g.work_identifiers[0].value = " ".into()),
            Some(EditionsField::WorkIdentifiers)
        );
        assert_eq!(
            check(&|g| g.other_identifiers =
                vec![isbn("9780593395561"); MAX_METADATA_GROUP_IDENTIFIERS + 1]),
            Some(EditionsField::OtherIdentifiers)
        );
        // The longest source id a plugin may report fits.
        let longest = format!("{}:{}", "a".repeat(64), "b".repeat(128));
        assert_eq!(
            check(&|g| g.other_identifiers[0].value.clone_from(&longest)),
            None
        );
        assert_eq!(
            check(&|g| g.other_identifiers[0].value = format!("{longest}b")),
            Some(EditionsField::OtherIdentifiers)
        );
        for rating in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(
                check(&|g| g.editions[0].rating_overall = Some(rating)),
                Some(EditionsField::EditionRating)
            );
        }
        assert_eq!(check(&|g| g.editions[0].rating_overall = Some(4.5)), None);
    }

    #[test]
    fn any_carrier_passes_when_none_is_named() {
        let mut g = group("9780593135204");
        g.editions[0].media_kind = MediaKind::Print;
        let any = MetadataEditionsParams {
            media_kinds: Vec::new(),
            ..params()
        };
        assert_eq!(
            validate_metadata_editions(&MetadataEditions { groups: vec![g] }, &any),
            Ok(())
        );
    }

    #[test]
    fn bytes_round_trip() {
        let reply = MetadataEditions {
            groups: vec![group("9780593135204")],
        };
        let bytes = encode_metadata_editions_bytes(&reply).expect("encode");
        assert_eq!(
            decode_metadata_editions_bytes(&bytes).expect("decode"),
            reply
        );
        assert!(decode_metadata_editions_bytes(&[1, 2, 3]).is_err());
        let err: PluginError = EditionsReplyError::TooManyGroups { count: 2, asked: 1 }.into();
        assert!(err.message.contains("2 groups"));
    }

    #[test]
    fn errors_name_the_broken_field() {
        let fields = [
            (EditionsField::Identifier, "identifier"),
            (EditionsField::WorkIdentifiers, "workIdentifiers"),
            (EditionsField::EditionCount, "editions"),
            (EditionsField::EditionMediaKind, "editions.mediaKind"),
            (EditionsField::EditionIdentifiers, "editions.identifiers"),
            (EditionsField::EditionRating, "editions.ratingOverall"),
            (EditionsField::OtherIdentifiers, "otherIdentifiers"),
        ];
        for (field, name) in fields {
            assert_eq!(
                EditionsReplyError::Group { index: 2, field }.to_string(),
                format!("editions group 2 has an invalid {name}")
            );
        }
        assert_eq!(
            EditionsReplyError::TooManyGroups { count: 3, asked: 2 }.to_string(),
            "editions reply carries 3 groups for 2 identifiers"
        );
    }
}
