//! Validation of `MetadataProvider.person` replies before the host keeps a
//! biography or picture of an author or narrator.
//!
//! The reply is bytes a jailed metadata guest produced, so the host checks
//! it here, sans-IO, against the request it answers and the bounds below.
//! The `metadata_person_reply` fuzz target drives these functions
//! (`fuzz/oracles/metadata_person_reply.rs`) with the same code the host
//! runs.

use crate::metadata_passages::{
    language_tag_ok, licence_ok, plain_field_ok, primary_language, reader_options,
};
use crate::{
    MetadataPerson, MetadataPersonParams, PersonBiography, PersonPicture, PluginError,
    PluginErrorCode,
};

/// Most ids of the person one `person` call sends.
pub const MAX_PERSON_IDS: usize = crate::plugin_capnp::MAX_PERSON_IDS as usize;

/// Most work identifiers one `person` call sends.
pub const MAX_PERSON_WORK_IDS: usize = crate::plugin_capnp::MAX_PERSON_WORK_IDS as usize;

/// Most language tags one `person` call asks for.
pub const MAX_PERSON_LANGUAGES: usize = crate::plugin_capnp::MAX_PERSON_LANGUAGES as usize;

/// Most biographies, and most pictures, one `person` reply carries.
pub const MAX_PERSON_ENTRIES: usize = crate::plugin_capnp::MAX_PERSON_ENTRIES as usize;

/// Longest biography text, in UTF-8 bytes.
pub const MAX_BIOGRAPHY_BYTES: usize = crate::plugin_capnp::MAX_BIOGRAPHY_BYTES as usize;

/// Longest address, revision, name or credit, in UTF-8 bytes.
pub const MAX_PERSON_FIELD_BYTES: usize = crate::plugin_capnp::MAX_PERSON_FIELD_BYTES as usize;

/// Longest source name or picture licence, in UTF-8 bytes.
pub const MAX_PERSON_LABEL_BYTES: usize = crate::plugin_capnp::MAX_PERSON_LABEL_BYTES as usize;

/// The part of a biography or picture that broke a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersonField {
    /// `language` was not a language tag, or not one the host asked for.
    Language,
    /// `text` was blank, too long, or held control characters other than
    /// line breaks and tabs.
    Text,
    /// `sourceName` was blank, too long, or held control characters.
    SourceName,
    /// `sourceUrl` was given but is not an `https://` address of at most
    /// [`MAX_PERSON_FIELD_BYTES`] bytes.
    SourceUrl,
    /// `revision` was given but is blank, too long, or holds control
    /// characters.
    Revision,
    /// `licence` was given but is not an SPDX-style identifier (biography)
    /// or a short plain name (picture).
    Licence,
    /// `imageUrl` was not an `https://` address of at most
    /// [`MAX_PERSON_FIELD_BYTES`] bytes.
    ImageUrl,
    /// `credit` was given but is blank, too long, or holds control
    /// characters.
    Credit,
}

impl PersonField {
    /// The field's wire name, for error messages.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Language => "language",
            Self::Text => "text",
            Self::SourceName => "sourceName",
            Self::SourceUrl => "sourceUrl",
            Self::Revision => "revision",
            Self::Licence => "licence",
            Self::ImageUrl => "imageUrl",
            Self::Credit => "credit",
        }
    }
}

/// Which list of a `person` reply an error is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersonList {
    /// `biographies`.
    Biographies,
    /// `pictures`.
    Pictures,
}

impl PersonList {
    /// The list's wire name, for error messages.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Biographies => "biographies",
            Self::Pictures => "pictures",
        }
    }
}

/// Why the host refused a `person` reply; nothing from a refused reply is
/// kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PersonReplyError {
    /// A list carried more than [`MAX_PERSON_ENTRIES`] entries.
    TooMany {
        /// The list that was too long.
        list: PersonList,
        /// Entries it carried.
        count: usize,
    },
    /// One entry broke a rule.
    Entry {
        /// The list the entry is in.
        list: PersonList,
        /// Position of the entry in that list.
        index: usize,
        /// The part that broke it.
        field: PersonField,
    },
}

impl std::fmt::Display for PersonReplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooMany { list, count } => write!(
                f,
                "person reply carries {count} {}; at most {MAX_PERSON_ENTRIES} are allowed",
                list.as_str()
            ),
            Self::Entry { list, index, field } => write!(
                f,
                "{} entry {index} has an invalid {}",
                list.as_str(),
                field.as_str()
            ),
        }
    }
}

impl std::error::Error for PersonReplyError {}

impl From<PersonReplyError> for PluginError {
    fn from(err: PersonReplyError) -> Self {
        let code = match err {
            PersonReplyError::TooMany { .. } => PluginErrorCode::LimitExceeded,
            PersonReplyError::Entry { .. } => PluginErrorCode::InvalidParams,
        };
        Self::new(code, err.to_string())
    }
}

/// Whether `value` is an `https://` address with a host, at most
/// [`MAX_PERSON_FIELD_BYTES`] bytes, with no whitespace or control
/// characters and no user name or password.
fn address_ok(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    value.len() <= MAX_PERSON_FIELD_BYTES
        && !host.is_empty()
        && !host.contains('@')
        && !value.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// Whether `value` holds something visible, is at most `max` bytes and has
/// no control characters.
fn words_ok(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && plain_field_ok(value, max)
}

/// Whether an absent value, or one `check` accepts, was given.
fn optional_ok(value: Option<&String>, check: impl Fn(&str) -> bool) -> bool {
    value.is_none_or(|value| check(value))
}

/// The first rule `biography` breaks, if any.
fn check_biography(biography: &PersonBiography, asked: &[String]) -> Option<PersonField> {
    let wanted = asked.is_empty() || asked.contains(&primary_language(&biography.language));
    if !language_tag_ok(&biography.language) || !wanted {
        return Some(PersonField::Language);
    }
    let text = &biography.text;
    if text.len() > MAX_BIOGRAPHY_BYTES
        || text.trim().is_empty()
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Some(PersonField::Text);
    }
    if !words_ok(&biography.source_name, MAX_PERSON_LABEL_BYTES) {
        return Some(PersonField::SourceName);
    }
    if !optional_ok(biography.source_url.as_ref(), address_ok) {
        return Some(PersonField::SourceUrl);
    }
    if !optional_ok(biography.revision.as_ref(), |value| {
        words_ok(value, MAX_PERSON_FIELD_BYTES)
    }) {
        return Some(PersonField::Revision);
    }
    if !optional_ok(biography.licence.as_ref(), licence_ok) {
        return Some(PersonField::Licence);
    }
    None
}

/// The first rule `picture` breaks, if any.
fn check_picture(picture: &PersonPicture) -> Option<PersonField> {
    if !address_ok(&picture.image_url) {
        return Some(PersonField::ImageUrl);
    }
    if !words_ok(&picture.source_name, MAX_PERSON_LABEL_BYTES) {
        return Some(PersonField::SourceName);
    }
    if !optional_ok(picture.source_url.as_ref(), address_ok) {
        return Some(PersonField::SourceUrl);
    }
    if !optional_ok(picture.credit.as_ref(), |value| {
        words_ok(value, MAX_PERSON_FIELD_BYTES)
    }) {
        return Some(PersonField::Credit);
    }
    if !optional_ok(picture.licence.as_ref(), |value| {
        words_ok(value, MAX_PERSON_LABEL_BYTES)
    }) {
        return Some(PersonField::Licence);
    }
    None
}

/// Checks one `person` reply against the request it answers.
///
/// # Arguments
///
/// * `reply` - The decoded reply (untrusted).
/// * `params` - The request the host sent.
///
/// # Errors
///
/// Returns the first rule the reply breaks: a list with more than
/// [`MAX_PERSON_ENTRIES`] entries, a language that is not a tag or not one
/// asked for (by primary subtag), blank or oversized text or text with
/// control characters, a blank source name, or an address, revision,
/// credit or licence that is present but malformed.
pub fn validate_metadata_person(
    reply: &MetadataPerson,
    params: &MetadataPersonParams,
) -> Result<(), PersonReplyError> {
    check_counts(reply.biographies.len(), reply.pictures.len())?;
    let asked: Vec<String> = params
        .languages
        .iter()
        .map(|tag| primary_language(tag))
        .collect();
    for (index, biography) in reply.biographies.iter().enumerate() {
        if let Some(field) = check_biography(biography, &asked) {
            return Err(PersonReplyError::Entry {
                list: PersonList::Biographies,
                index,
                field,
            });
        }
    }
    for (index, picture) in reply.pictures.iter().enumerate() {
        if let Some(field) = check_picture(picture) {
            return Err(PersonReplyError::Entry {
                list: PersonList::Pictures,
                index,
                field,
            });
        }
    }
    Ok(())
}

/// Refuses a reply whose lists are too long.
///
/// # Errors
///
/// [`PersonReplyError::TooMany`] naming the first list over
/// [`MAX_PERSON_ENTRIES`].
fn check_counts(biographies: usize, pictures: usize) -> Result<(), PersonReplyError> {
    for (list, count) in [
        (PersonList::Biographies, biographies),
        (PersonList::Pictures, pictures),
    ] {
        if count > MAX_PERSON_ENTRIES {
            return Err(PersonReplyError::TooMany { list, count });
        }
    }
    Ok(())
}

/// Checks a `person` request before it is sent.
///
/// # Errors
///
/// `invalid_params` for a blank or oversized name, no role, or a list over
/// its bound.
pub fn validate_metadata_person_params(params: &MetadataPersonParams) -> Result<(), PluginError> {
    if !words_ok(&params.name, MAX_PERSON_FIELD_BYTES) || params.roles.is_empty() {
        return Err(PluginError::invalid_params(
            "person needs a name and at least one role",
        ));
    }
    if params.ids.len() > MAX_PERSON_IDS
        || params.work_identifiers.len() > MAX_PERSON_WORK_IDS
        || params.languages.len() > MAX_PERSON_LANGUAGES
    {
        return Err(PluginError::invalid_params(format!(
            "person sends {} ids, {} work identifiers and {} languages; at most \
             {MAX_PERSON_IDS}, {MAX_PERSON_WORK_IDS} and {MAX_PERSON_LANGUAGES} are allowed",
            params.ids.len(),
            params.work_identifiers.len(),
            params.languages.len()
        )));
    }
    Ok(())
}

/// Reads a `MetadataPerson`, counting its lists before decoding them, so a
/// guest cannot make the host decode an unbounded list.
///
/// # Errors
///
/// `limit_exceeded` for a list over [`MAX_PERSON_ENTRIES`], or
/// `unavailable` for a malformed message.
pub(crate) fn read_bounded(
    reader: crate::plugin_capnp::metadata_person::Reader<'_>,
) -> Result<MetadataPerson, PluginError> {
    let malformed = |err: capnp::Error| PluginError::unavailable(err.to_string());
    let biographies = reader.get_biographies().map_err(malformed)?;
    let pictures = reader.get_pictures().map_err(malformed)?;
    let count = |len: u32| usize::try_from(len).unwrap_or(usize::MAX);
    check_counts(count(biographies.len()), count(pictures.len()))?;
    crate::read_metadata_person(reader).map_err(malformed)
}

/// Decodes an unpacked single-segment Cap'n Proto message whose root is a
/// `MetadataPerson`, with a traversal budget derived from the input size.
///
/// The host decodes replies through the RPC layer; this byte entry point
/// serves the `metadata_person_reply` fuzz target and its corpus replay.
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
pub fn decode_metadata_person_bytes(bytes: &[u8]) -> capnp::Result<MetadataPerson> {
    let reader =
        capnp::serialize::read_message(&mut std::io::Cursor::new(bytes), reader_options(bytes))?;
    crate::read_metadata_person(
        reader.get_root::<crate::plugin_capnp::metadata_person::Reader<'_>>()?,
    )
}

/// Encodes `reply` as an unpacked single-segment Cap'n Proto message, the
/// inverse of [`decode_metadata_person_bytes`].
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
pub fn encode_metadata_person_bytes(reply: &MetadataPerson) -> capnp::Result<Vec<u8>> {
    let mut message = capnp::message::Builder::new_default();
    crate::write_metadata_person(
        message.init_root::<crate::plugin_capnp::metadata_person::Builder<'_>>(),
        reply,
    )?;
    Ok(capnp::serialize::write_message_to_words(&message))
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::*;
    use crate::CreditRole;

    fn params() -> MetadataPersonParams {
        MetadataPersonParams {
            name: "Jane Doe".into(),
            roles: vec![CreditRole::Author],
            ids: Vec::new(),
            work_identifiers: Vec::new(),
            languages: vec!["en".into(), "de".into()],
        }
    }

    fn biography() -> PersonBiography {
        PersonBiography {
            language: "en".into(),
            text: "Jane Doe writes.\n\nShe lives by the sea.".into(),
            source_name: "Wikipedia".into(),
            source_url: Some("https://en.wikipedia.org/w/index.php?title=Jane_Doe&oldid=1".into()),
            revision: Some("1".into()),
            licence: Some("CC-BY-SA-4.0".into()),
        }
    }

    fn picture() -> PersonPicture {
        PersonPicture {
            image_url: "https://upload.wikimedia.org/a.jpg".into(),
            source_name: "Wikimedia Commons".into(),
            source_url: Some("https://commons.wikimedia.org/wiki/File:A.jpg".into()),
            credit: Some("A. Photographer".into()),
            licence: Some("CC BY-SA 4.0".into()),
        }
    }

    /// The field a changed biography is refused for.
    fn bio_field(edit: &dyn Fn(&mut PersonBiography)) -> Option<PersonField> {
        let mut entry = biography();
        edit(&mut entry);
        let reply = MetadataPerson {
            biographies: vec![entry],
            pictures: Vec::new(),
        };
        refused(&reply)
    }

    /// The field a changed picture is refused for.
    fn picture_field(edit: &dyn Fn(&mut PersonPicture)) -> Option<PersonField> {
        let mut entry = picture();
        edit(&mut entry);
        let reply = MetadataPerson {
            biographies: Vec::new(),
            pictures: vec![entry],
        };
        refused(&reply)
    }

    /// The field `reply` is refused for, or `None` when it is accepted.
    fn refused(reply: &MetadataPerson) -> Option<PersonField> {
        match validate_metadata_person(reply, &params()) {
            Err(PersonReplyError::Entry { field, .. }) => Some(field),
            Err(PersonReplyError::TooMany { .. }) => panic!("one entry"),
            Ok(()) => None,
        }
    }

    #[test]
    fn a_biography_and_a_picture_pass() {
        assert_eq!(bio_field(&|_| ()), None);
        assert_eq!(bio_field(&|b| b.language = "en-GB".into()), None);
        assert_eq!(
            bio_field(&|b| {
                b.source_url = None;
                b.revision = None;
                b.licence = None;
            }),
            None
        );
        assert_eq!(picture_field(&|_| ()), None);
        assert_eq!(
            picture_field(&|p| {
                p.source_url = None;
                p.credit = None;
                p.licence = None;
            }),
            None
        );
        assert_eq!(refused(&MetadataPerson::default()), None);
        let any = MetadataPersonParams {
            languages: Vec::new(),
            ..params()
        };
        let mut french = biography();
        french.language = "fr".into();
        let reply = MetadataPerson {
            biographies: vec![french],
            pictures: vec![picture()],
        };
        assert_eq!(validate_metadata_person(&reply, &any), Ok(()));
    }

    #[test]
    fn each_biography_field_is_checked() {
        for language in ["fr", "e n", "", "1n"] {
            assert_eq!(
                bio_field(&|b| b.language = language.into()),
                Some(PersonField::Language),
                "{language}"
            );
        }
        for text in [
            String::new(),
            " \n".into(),
            "bell\u{7}".into(),
            "a".repeat(MAX_BIOGRAPHY_BYTES + 1),
        ] {
            assert_eq!(
                bio_field(&|b| b.text.clone_from(&text)),
                Some(PersonField::Text)
            );
        }
        for name in [
            String::new(),
            "a\nb".into(),
            "a".repeat(MAX_PERSON_LABEL_BYTES + 1),
        ] {
            assert_eq!(
                bio_field(&|b| b.source_name.clone_from(&name)),
                Some(PersonField::SourceName)
            );
        }
        for url in [
            "http://en.wikipedia.org/wiki/X",
            "https://",
            "https:///wiki/X",
            "https://user@en.wikipedia.org/",
            "https://en.wikipedia.org/wiki/A B",
            "",
        ] {
            assert_eq!(
                bio_field(&|b| b.source_url = Some(url.into())),
                Some(PersonField::SourceUrl),
                "{url}"
            );
        }
        assert_eq!(
            bio_field(&|b| b.revision = Some(" ".into())),
            Some(PersonField::Revision)
        );
        assert_eq!(
            bio_field(&|b| b.licence = Some("CC BY-SA".into())),
            Some(PersonField::Licence)
        );
    }

    #[test]
    fn each_picture_field_is_checked() {
        assert_eq!(
            picture_field(&|p| p.image_url = "http://a.example/a.jpg".into()),
            Some(PersonField::ImageUrl)
        );
        assert_eq!(
            picture_field(
                &|p| p.image_url = format!("https://{}", "a".repeat(MAX_PERSON_FIELD_BYTES))
            ),
            Some(PersonField::ImageUrl)
        );
        assert_eq!(
            picture_field(&|p| p.source_name = " ".into()),
            Some(PersonField::SourceName)
        );
        assert_eq!(
            picture_field(&|p| p.source_url = Some("ftp://a".into())),
            Some(PersonField::SourceUrl)
        );
        assert_eq!(
            picture_field(&|p| p.credit = Some("a\u{0}".into())),
            Some(PersonField::Credit)
        );
        assert_eq!(
            picture_field(&|p| p.licence = Some("a".repeat(MAX_PERSON_LABEL_BYTES + 1))),
            Some(PersonField::Licence)
        );
    }

    #[test]
    fn long_lists_are_refused_before_and_after_decoding() {
        for (reply, list) in [
            (
                MetadataPerson {
                    biographies: vec![biography(); MAX_PERSON_ENTRIES + 1],
                    pictures: Vec::new(),
                },
                PersonList::Biographies,
            ),
            (
                MetadataPerson {
                    biographies: Vec::new(),
                    pictures: vec![picture(); MAX_PERSON_ENTRIES + 1],
                },
                PersonList::Pictures,
            ),
        ] {
            let expected = PersonReplyError::TooMany {
                list,
                count: MAX_PERSON_ENTRIES + 1,
            };
            assert_eq!(
                validate_metadata_person(&reply, &params()),
                Err(expected.clone())
            );
            let mut message = capnp::message::Builder::new_default();
            let mut root = message.init_root::<crate::plugin_capnp::metadata_person::Builder<'_>>();
            crate::write_metadata_person(root.reborrow(), &reply).expect("write");
            let err = read_bounded(root.into_reader()).expect_err("too many");
            assert_eq!(err.code, PluginErrorCode::LimitExceeded);
            assert_eq!(err.message, expected.to_string());
        }
    }

    #[test]
    fn requests_are_bounded() {
        assert!(validate_metadata_person_params(&params()).is_ok());
        let refused = |edit: &dyn Fn(&mut MetadataPersonParams)| {
            let mut changed = params();
            edit(&mut changed);
            validate_metadata_person_params(&changed).is_err()
        };
        assert!(refused(&|p| p.name = " ".into()));
        assert!(refused(&|p| p.roles.clear()));
        assert!(refused(
            &|p| p.ids = vec![crate::PersonId::default(); MAX_PERSON_IDS + 1]
        ));
        assert!(refused(
            &|p| p.languages = vec!["en".into(); MAX_PERSON_LANGUAGES + 1]
        ));
    }

    #[test]
    fn bytes_round_trip_and_errors_read_well() {
        let reply = MetadataPerson {
            biographies: vec![biography()],
            pictures: vec![picture()],
        };
        let bytes = encode_metadata_person_bytes(&reply).expect("encode");
        assert_eq!(decode_metadata_person_bytes(&bytes).expect("decode"), reply);
        assert!(decode_metadata_person_bytes(&[1, 2, 3]).is_err());
        let fields = [
            (PersonField::Language, "language"),
            (PersonField::Text, "text"),
            (PersonField::SourceName, "sourceName"),
            (PersonField::SourceUrl, "sourceUrl"),
            (PersonField::Revision, "revision"),
            (PersonField::Licence, "licence"),
            (PersonField::ImageUrl, "imageUrl"),
            (PersonField::Credit, "credit"),
        ];
        for (field, name) in fields {
            let err = PersonReplyError::Entry {
                list: PersonList::Pictures,
                index: 1,
                field,
            };
            assert_eq!(
                err.to_string(),
                format!("pictures entry 1 has an invalid {name}")
            );
            assert_eq!(PluginError::from(err).code, PluginErrorCode::InvalidParams);
        }
    }
}
