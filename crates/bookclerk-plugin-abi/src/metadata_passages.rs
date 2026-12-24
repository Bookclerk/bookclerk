//! Validation of `MetadataProvider.passages` replies before the host embeds
//! a passage into a work's narrative vector.
//!
//! The reply is bytes a jailed metadata guest produced, so the host checks
//! it here, sans-IO, against the request it answers and the bounds below.
//! The `metadata_passages_reply` fuzz target drives these functions
//! (`fuzz/oracles/metadata_passages_reply.rs`) with the same code the host
//! runs.

use crate::{MetadataPassage, MetadataPassages, MetadataPassagesParams, PassageKind, PluginError};

/// Most identifiers one `passages` call sends.
pub const MAX_PASSAGE_IDS: usize = crate::plugin_capnp::MAX_PASSAGE_IDS as usize;

/// Most language tags one `passages` call asks for.
pub const MAX_PASSAGE_LANGUAGES: usize = crate::plugin_capnp::MAX_PASSAGE_LANGUAGES as usize;

/// Most passages one `passages` reply carries.
pub const MAX_PASSAGES: usize = crate::plugin_capnp::MAX_PASSAGES as usize;

/// Longest passage text, in UTF-8 bytes.
pub const MAX_PASSAGE_BYTES: usize = crate::plugin_capnp::MAX_PASSAGE_BYTES as usize;

/// Longest passage source URL, title or revision, in UTF-8 bytes.
pub const MAX_PASSAGE_FIELD_BYTES: usize = crate::plugin_capnp::MAX_PASSAGE_FIELD_BYTES as usize;

/// Longest language tag (BCP 47 allows 35 characters in practice).
const MAX_LANGUAGE_BYTES: usize = 35;

/// Longest SPDX licence identifier the host accepts.
const MAX_LICENCE_BYTES: usize = 64;

/// The part of a passage that broke a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PassagesField {
    /// `kind` was `unspecified`.
    Kind,
    /// `language` was not a language tag, or not one the host asked for.
    Language,
    /// `text` was empty, too long, or held control characters other than
    /// line breaks and tabs.
    Text,
    /// `sourceUrl` was not an `https://` address of at most
    /// [`MAX_PASSAGE_FIELD_BYTES`] bytes.
    SourceUrl,
    /// `revision` was empty, too long, or held control characters.
    Revision,
    /// `licence` was not an SPDX-style identifier.
    Licence,
    /// `title` was too long or held control characters.
    Title,
}

impl PassagesField {
    /// The field's wire name, for error messages.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Kind => "kind",
            Self::Language => "language",
            Self::Text => "text",
            Self::SourceUrl => "sourceUrl",
            Self::Revision => "revision",
            Self::Licence => "licence",
            Self::Title => "title",
        }
    }
}

/// Why the host refused a `passages` reply; nothing from a refused reply is
/// embedded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PassagesReplyError {
    /// The reply carried more than [`MAX_PASSAGES`] passages.
    TooManyPassages {
        /// Passages the reply carried.
        count: usize,
    },
    /// One passage broke a rule.
    Passage {
        /// Position of the passage in the reply.
        index: usize,
        /// The part that broke it.
        field: PassagesField,
    },
}

impl std::fmt::Display for PassagesReplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooManyPassages { count } => write!(
                f,
                "passages reply carries {count} passages; at most {MAX_PASSAGES} are allowed"
            ),
            Self::Passage { index, field } => {
                write!(f, "passage {index} has an invalid {}", field.as_str())
            }
        }
    }
}

impl std::error::Error for PassagesReplyError {}

impl From<PassagesReplyError> for PluginError {
    fn from(err: PassagesReplyError) -> Self {
        Self::invalid_params(err.to_string())
    }
}

/// The primary subtag of a language tag, lower-cased (`en` of `en-GB`).
#[must_use]
pub fn primary_language(tag: &str) -> String {
    tag.split(['-', '_'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// Whether `tag` looks like a language tag: 2 to 35 ASCII letters, digits
/// and hyphens, starting with a letter.
pub(crate) fn language_tag_ok(tag: &str) -> bool {
    (2..=MAX_LANGUAGE_BYTES).contains(&tag.len())
        && tag.starts_with(|c: char| c.is_ascii_alphabetic())
        && tag.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// Whether `value` is at most `max` bytes and free of control characters.
pub(crate) fn plain_field_ok(value: &str, max: usize) -> bool {
    value.len() <= max && !value.chars().any(char::is_control)
}

/// Whether `url` is an `https://` address with a host, at most
/// [`MAX_PASSAGE_FIELD_BYTES`] bytes, with no whitespace or control
/// characters.
fn source_url_ok(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    url.len() <= MAX_PASSAGE_FIELD_BYTES
        && !rest.starts_with(['/', '?', '#'])
        && !rest.is_empty()
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// Whether `licence` is an SPDX-style identifier: 1 to 64 ASCII letters,
/// digits, `.`, `+` and `-`.
pub(crate) fn licence_ok(licence: &str) -> bool {
    (1..=MAX_LICENCE_BYTES).contains(&licence.len())
        && licence
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '-'))
}

/// Whether `text` holds words, is at most [`MAX_PASSAGE_BYTES`] bytes, and
/// carries no control characters besides line breaks and tabs.
fn text_ok(text: &str) -> bool {
    text.len() <= MAX_PASSAGE_BYTES
        && !text.trim().is_empty()
        && !text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
}

/// The first rule `passage` breaks, if any.
fn check_passage(passage: &MetadataPassage, asked: &[String]) -> Option<PassagesField> {
    if passage.kind == PassageKind::Unspecified {
        return Some(PassagesField::Kind);
    }
    let wanted = asked.is_empty() || asked.contains(&primary_language(&passage.language));
    if !language_tag_ok(&passage.language) || !wanted {
        return Some(PassagesField::Language);
    }
    if !text_ok(&passage.text) {
        return Some(PassagesField::Text);
    }
    if !source_url_ok(&passage.source_url) {
        return Some(PassagesField::SourceUrl);
    }
    if passage.revision.trim().is_empty()
        || !plain_field_ok(&passage.revision, MAX_PASSAGE_FIELD_BYTES)
    {
        return Some(PassagesField::Revision);
    }
    if !licence_ok(&passage.licence) {
        return Some(PassagesField::Licence);
    }
    if !plain_field_ok(&passage.title, MAX_PASSAGE_FIELD_BYTES) {
        return Some(PassagesField::Title);
    }
    None
}

/// Checks one `passages` reply against the request it answers.
///
/// # Arguments
///
/// * `reply` - The decoded reply (untrusted).
/// * `params` - The request the host sent.
///
/// # Errors
///
/// Returns the first rule the reply breaks: more than [`MAX_PASSAGES`]
/// passages, an `unspecified` kind, a language that is not a tag or not
/// one asked for (by primary subtag), empty or oversized text or text with
/// control characters, a source URL that is not `https://`, an empty or
/// oversized revision, a licence that is not an SPDX-style identifier, or
/// an oversized title.
pub fn validate_metadata_passages(
    reply: &MetadataPassages,
    params: &MetadataPassagesParams,
) -> Result<(), PassagesReplyError> {
    if reply.passages.len() > MAX_PASSAGES {
        return Err(PassagesReplyError::TooManyPassages {
            count: reply.passages.len(),
        });
    }
    let asked: Vec<String> = params
        .languages
        .iter()
        .map(|tag| primary_language(tag))
        .collect();
    for (index, passage) in reply.passages.iter().enumerate() {
        if let Some(field) = check_passage(passage, &asked) {
            return Err(PassagesReplyError::Passage { index, field });
        }
    }
    Ok(())
}

/// Reader options for a fuzz input: a traversal budget derived from its size.
pub(crate) fn reader_options(bytes: &[u8]) -> capnp::message::ReaderOptions {
    let words = (bytes.len() / 8).saturating_add(16);
    let mut opts = capnp::message::ReaderOptions::new();
    opts.traversal_limit_in_words(Some(words));
    opts.nesting_limit(32);
    opts
}

/// Decodes an unpacked single-segment Cap'n Proto message whose root is a
/// `MetadataPassages`, with a traversal budget derived from the input size.
///
/// The host decodes replies through the RPC layer; this byte entry point
/// serves the `metadata_passages_reply` fuzz target and its corpus replay.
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
pub fn decode_metadata_passages_bytes(bytes: &[u8]) -> capnp::Result<MetadataPassages> {
    let reader =
        capnp::serialize::read_message(&mut std::io::Cursor::new(bytes), reader_options(bytes))?;
    crate::read_metadata_passages(
        reader.get_root::<crate::plugin_capnp::metadata_passages::Reader<'_>>()?,
    )
}

/// Encodes `reply` as an unpacked single-segment Cap'n Proto message, the
/// inverse of [`decode_metadata_passages_bytes`].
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
pub fn encode_metadata_passages_bytes(reply: &MetadataPassages) -> capnp::Result<Vec<u8>> {
    let mut message = capnp::message::Builder::new_default();
    crate::write_metadata_passages(
        message.init_root::<crate::plugin_capnp::metadata_passages::Builder<'_>>(),
        reply,
    )?;
    Ok(capnp::serialize::write_message_to_words(&message))
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::*;
    use crate::{Identifier, IdentifierScheme};

    fn params() -> MetadataPassagesParams {
        MetadataPassagesParams {
            identifiers: vec![Identifier {
                scheme: IdentifierScheme::OpenLibraryWork,
                value: "OL21745884W".into(),
                marketplace: None,
            }],
            languages: vec!["en".into(), "de".into()],
        }
    }

    fn plot() -> MetadataPassage {
        MetadataPassage {
            kind: PassageKind::Plot,
            language: "en".into(),
            text: "Ryland Grace wakes alone on a spaceship.\n\nHe cannot remember why.".into(),
            source_url: "https://en.wikipedia.org/w/index.php?title=Project_Hail_Mary&oldid=1"
                .into(),
            revision: "1".into(),
            licence: "CC-BY-SA-4.0".into(),
            title: "Project Hail Mary".into(),
        }
    }

    fn field(edit: &dyn Fn(&mut MetadataPassage)) -> Option<PassagesField> {
        let mut passage = plot();
        edit(&mut passage);
        match validate_metadata_passages(
            &MetadataPassages {
                passages: vec![passage],
            },
            &params(),
        ) {
            Err(PassagesReplyError::Passage { field, .. }) => Some(field),
            Err(PassagesReplyError::TooManyPassages { .. }) => panic!("one passage"),
            Ok(()) => None,
        }
    }

    #[test]
    fn a_plot_in_an_asked_language_passes() {
        assert_eq!(field(&|_| ()), None);
        assert_eq!(field(&|p| p.language = "en-GB".into()), None);
        assert_eq!(field(&|p| p.title = String::new()), None);
        assert_eq!(
            validate_metadata_passages(&MetadataPassages::default(), &params()),
            Ok(())
        );
        let any = MetadataPassagesParams {
            languages: Vec::new(),
            ..params()
        };
        let mut french = plot();
        french.language = "fr".into();
        assert_eq!(
            validate_metadata_passages(
                &MetadataPassages {
                    passages: vec![french]
                },
                &any
            ),
            Ok(())
        );
    }

    #[test]
    fn each_field_is_checked() {
        assert_eq!(
            field(&|p| p.kind = PassageKind::Unspecified),
            Some(PassagesField::Kind)
        );
        assert_eq!(
            field(&|p| p.language = "fr".into()),
            Some(PassagesField::Language)
        );
        assert_eq!(
            field(&|p| p.language = "e n".into()),
            Some(PassagesField::Language)
        );
        assert_eq!(
            field(&|p| p.text = " \n ".into()),
            Some(PassagesField::Text)
        );
        assert_eq!(
            field(&|p| p.text = "a".repeat(MAX_PASSAGE_BYTES + 1)),
            Some(PassagesField::Text)
        );
        assert_eq!(
            field(&|p| p.text = "bell\u{7}".into()),
            Some(PassagesField::Text)
        );
        assert_eq!(field(&|p| p.text = "a\tb\r\nc".into()), None);
        for url in [
            "http://en.wikipedia.org/wiki/X",
            "https://",
            "https:///wiki/X",
            "https://en.wikipedia.org/wiki/A B",
        ] {
            assert_eq!(
                field(&|p| p.source_url = url.into()),
                Some(PassagesField::SourceUrl),
                "{url}"
            );
        }
        assert_eq!(
            field(&|p| p.source_url = format!("https://{}", "a".repeat(MAX_PASSAGE_FIELD_BYTES))),
            Some(PassagesField::SourceUrl)
        );
        assert_eq!(
            field(&|p| p.revision = String::new()),
            Some(PassagesField::Revision)
        );
        assert_eq!(
            field(&|p| p.revision = "1\n".into()),
            Some(PassagesField::Revision)
        );
        assert_eq!(
            field(&|p| p.licence = "CC BY-SA".into()),
            Some(PassagesField::Licence)
        );
        assert_eq!(
            field(&|p| p.licence = String::new()),
            Some(PassagesField::Licence)
        );
        assert_eq!(
            field(&|p| p.title = "x".repeat(MAX_PASSAGE_FIELD_BYTES + 1)),
            Some(PassagesField::Title)
        );
    }

    #[test]
    fn too_many_passages_are_refused() {
        let reply = MetadataPassages {
            passages: vec![plot(); MAX_PASSAGES + 1],
        };
        assert_eq!(
            validate_metadata_passages(&reply, &params()),
            Err(PassagesReplyError::TooManyPassages {
                count: MAX_PASSAGES + 1
            })
        );
    }

    #[test]
    fn bytes_round_trip_and_errors_read_well() {
        let reply = MetadataPassages {
            passages: vec![plot()],
        };
        let bytes = encode_metadata_passages_bytes(&reply).expect("encode");
        assert_eq!(
            decode_metadata_passages_bytes(&bytes).expect("decode"),
            reply
        );
        assert!(decode_metadata_passages_bytes(&[1, 2, 3]).is_err());
        let err: PluginError = PassagesReplyError::TooManyPassages { count: 9 }.into();
        assert!(err.message.contains("9 passages"));
        let fields = [
            (PassagesField::Kind, "kind"),
            (PassagesField::Language, "language"),
            (PassagesField::Text, "text"),
            (PassagesField::SourceUrl, "sourceUrl"),
            (PassagesField::Revision, "revision"),
            (PassagesField::Licence, "licence"),
            (PassagesField::Title, "title"),
        ];
        for (field, name) in fields {
            assert_eq!(
                PassagesReplyError::Passage { index: 1, field }.to_string(),
                format!("passage 1 has an invalid {name}")
            );
        }
        assert_eq!(primary_language("pt_BR"), "pt");
    }
}
