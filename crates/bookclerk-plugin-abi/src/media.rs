//! The media a plugin declares it works with, and the checks the host runs
//! against that declaration.
//!
//! Storefronts and metadata providers declare `MediaSupport` in
//! `plugin.toml` (`[media]`) and in `describe()`. The declaration is
//! required, never defaulted: a plugin with those entrypoints and an empty
//! or `unspecified` declaration is refused at spawn, and every record it
//! returns must name kinds inside it. A `fetchTitle` reply must name a
//! carrier the plugin declared it fetches and list its files by role. The
//! checks are sans-IO so the fuzz targets and the host run the same code.

use crate::{
    ExpressionKind, FetchedFileRole, MediaKind, MediaSupport, PlainFetch, WorkKind,
    MAX_FETCHED_FILES, MAX_FETCH_KEY_BYTES, MAX_FETCH_VALIDATOR_BYTES,
};

/// Why a `MediaSupport` declaration, or a record against it, was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaError {
    /// A plugin that must declare its media left `workKinds` or `lists`
    /// empty.
    Missing(&'static str),
    /// A plugin that may not declare media (it exports neither the
    /// storefront nor the metadata entrypoint) declared some.
    NotAllowed,
    /// A declaration list named `unspecified`.
    UnspecifiedInDeclaration(&'static str),
    /// `fetches` named a carrier `lists` does not.
    FetchNotListed(MediaKind),
    /// A metadata provider declared `fetches`; only storefronts download.
    FetchWithoutStorefront,
    /// A record left one of its kinds `unspecified`.
    UnspecifiedKind(&'static str),
    /// A record's work kind is not in `workKinds`.
    WorkKindNotDeclared(WorkKind),
    /// A record's carrier is not in `lists`.
    MediaKindNotDeclared(MediaKind),
}

impl std::fmt::Display for MediaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing(field) => write!(f, "media declaration `{field}` is empty"),
            Self::NotAllowed => {
                f.write_str("media declaration needs the `storefront` or `metadata` entrypoint")
            }
            Self::UnspecifiedInDeclaration(field) => {
                write!(f, "media declaration `{field}` names `unspecified`")
            }
            Self::FetchNotListed(kind) => {
                write!(f, "media declaration fetches {kind:?} but does not list it")
            }
            Self::FetchWithoutStorefront => {
                f.write_str("media declaration `fetches` needs the `storefront` entrypoint")
            }
            Self::UnspecifiedKind(field) => write!(f, "record leaves `{field}` unspecified"),
            Self::WorkKindNotDeclared(kind) => {
                write!(
                    f,
                    "record work kind {kind:?} is outside the plugin's declaration"
                )
            }
            Self::MediaKindNotDeclared(kind) => {
                write!(
                    f,
                    "record carrier {kind:?} is outside the plugin's declaration"
                )
            }
        }
    }
}

impl std::error::Error for MediaError {}

/// Whether a declaration says nothing at all (every list empty).
#[must_use]
pub fn media_support_is_empty(media: &MediaSupport) -> bool {
    media.work_kinds.is_empty() && media.lists.is_empty() && media.fetches.is_empty()
}

/// Checks a declaration on its own.
///
/// # Arguments
///
/// * `media` - The declaration (from `plugin.toml` or `describe()`).
/// * `storefront` - Whether the plugin exports the storefront entrypoint.
/// * `metadata` - Whether the plugin exports the metadata entrypoint.
///
/// # Errors
///
/// Returns the first rule the declaration breaks: a storefront or metadata
/// provider must name at least one work kind and one listed carrier, no
/// list may name `unspecified`, `fetches` must be a subset of `lists` and
/// is for storefronts only, and any other plugin must declare nothing.
pub fn validate_media_support(
    media: &MediaSupport,
    storefront: bool,
    metadata: bool,
) -> Result<(), MediaError> {
    if !storefront && !metadata {
        return if media_support_is_empty(media) {
            Ok(())
        } else {
            Err(MediaError::NotAllowed)
        };
    }
    if media.work_kinds.is_empty() {
        return Err(MediaError::Missing("workKinds"));
    }
    if media.lists.is_empty() {
        return Err(MediaError::Missing("lists"));
    }
    if media.work_kinds.contains(&WorkKind::Unspecified) {
        return Err(MediaError::UnspecifiedInDeclaration("workKinds"));
    }
    if media.lists.contains(&MediaKind::Unspecified) {
        return Err(MediaError::UnspecifiedInDeclaration("lists"));
    }
    if media.fetches.contains(&MediaKind::Unspecified) {
        return Err(MediaError::UnspecifiedInDeclaration("fetches"));
    }
    if !storefront && !media.fetches.is_empty() {
        return Err(MediaError::FetchWithoutStorefront);
    }
    if let Some(kind) = media.fetches.iter().find(|k| !media.lists.contains(k)) {
        return Err(MediaError::FetchNotListed(*kind));
    }
    Ok(())
}

/// Whether two declarations name the same kinds, ignoring order and
/// repeats: the host requires `describe()` to say what `plugin.toml` says.
#[must_use]
pub fn same_media_support(a: &MediaSupport, b: &MediaSupport) -> bool {
    fn same<T: PartialEq>(x: &[T], y: &[T]) -> bool {
        x.iter().all(|v| y.contains(v)) && y.iter().all(|v| x.contains(v))
    }
    same(&a.work_kinds, &b.work_kinds) && same(&a.lists, &b.lists) && same(&a.fetches, &b.fetches)
}

/// Checks one record's kinds against the plugin's declaration.
///
/// # Arguments
///
/// * `media` - The plugin's declaration.
/// * `work` - The record's work kind.
/// * `expression` - The record's expression kind.
/// * `carrier` - The record's media kind.
///
/// # Errors
///
/// Returns [`MediaError::UnspecifiedKind`] when the record leaves a kind
/// unspecified, or a `*NotDeclared` error when its work kind or carrier is
/// outside the declaration.
pub fn check_record_kinds(
    media: &MediaSupport,
    work: WorkKind,
    expression: ExpressionKind,
    carrier: MediaKind,
) -> Result<(), MediaError> {
    if work == WorkKind::Unspecified {
        return Err(MediaError::UnspecifiedKind("workKind"));
    }
    if expression == ExpressionKind::Unspecified {
        return Err(MediaError::UnspecifiedKind("expressionKind"));
    }
    if carrier == MediaKind::Unspecified {
        return Err(MediaError::UnspecifiedKind("mediaKind"));
    }
    if !media.work_kinds.contains(&work) {
        return Err(MediaError::WorkKindNotDeclared(work));
    }
    if !media.lists.contains(&carrier) {
        return Err(MediaError::MediaKindNotDeclared(carrier));
    }
    Ok(())
}

/// Why a `fetchTitle` reply ([`PlainFetch`]) was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchError {
    /// `mediaKind` was left `unspecified`.
    UnspecifiedCarrier,
    /// `mediaKind` is not in the plugin's declared `fetches`.
    CarrierNotFetched(MediaKind),
    /// A file left its role `unspecified`.
    UnspecifiedRole {
        /// Index of the file in `files`.
        index: usize,
    },
    /// The reply listed more than `maxFetchedFiles` files.
    TooManyFiles(usize),
    /// A file's key is not 1 to `maxFetchKeyBytes` of `[a-z0-9-]`.
    BadKey {
        /// Index of the file in `files`.
        index: usize,
    },
    /// A file repeated an earlier file's key.
    DuplicateKey {
        /// Index of the file in `files`.
        index: usize,
    },
    /// A file's validator is longer than `maxFetchValidatorBytes`.
    ValidatorTooLong {
        /// Index of the file in `files`.
        index: usize,
    },
    /// The reply listed neither a `part` nor a `whole` file.
    NoContent,
    /// The reply listed both `part`s and a `whole` file.
    PartsAndWhole,
    /// The reply listed more than one `whole` file.
    SecondWhole,
    /// The reply listed more than one `cover`.
    SecondCover,
    /// The reply listed more than one `catalogRecord`.
    SecondCatalogRecord,
    /// The reply listed more than one `annotations` file.
    SecondAnnotations,
    /// The reply listed more than one `companionPdf`.
    SecondCompanionPdf,
    /// The reply to a records-only fetch listed a file that is neither a
    /// `catalogRecord` nor an `annotations` file.
    NotARecord {
        /// Index of the file in `files`.
        index: usize,
    },
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnspecifiedCarrier => f.write_str("fetch leaves `mediaKind` unspecified"),
            Self::CarrierNotFetched(kind) => {
                write!(
                    f,
                    "fetch carrier {kind:?} is outside the plugin's declared `fetches`"
                )
            }
            Self::UnspecifiedRole { index } => {
                write!(f, "fetched file {index} leaves its role unspecified")
            }
            Self::TooManyFiles(count) => write!(
                f,
                "fetch lists {count} files, more than the {MAX_FETCHED_FILES} allowed"
            ),
            Self::BadKey { index } => write!(
                f,
                "fetched file {index} has a key that is not 1 to {MAX_FETCH_KEY_BYTES} of [a-z0-9-]"
            ),
            Self::DuplicateKey { index } => {
                write!(f, "fetched file {index} repeats an earlier file's key")
            }
            Self::ValidatorTooLong { index } => write!(
                f,
                "fetched file {index} has a validator longer than {MAX_FETCH_VALIDATOR_BYTES} bytes"
            ),
            Self::NoContent => f.write_str("fetch lists no `part` or `whole` file"),
            Self::PartsAndWhole => f.write_str("fetch lists both `part` files and a `whole` file"),
            Self::SecondWhole => f.write_str("fetch lists more than one `whole` file"),
            Self::SecondCover => f.write_str("fetch lists more than one `cover`"),
            Self::SecondCatalogRecord => f.write_str("fetch lists more than one `catalogRecord`"),
            Self::SecondAnnotations => f.write_str("fetch lists more than one `annotations` file"),
            Self::SecondCompanionPdf => f.write_str("fetch lists more than one `companionPdf`"),
            Self::NotARecord { index } => write!(
                f,
                "fetched file {index} is not a store record, though only records were asked for"
            ),
        }
    }
}

impl std::error::Error for FetchError {}

/// Checks a `fetchTitle` reply against the plugin's declaration.
///
/// The carrier must be one the plugin declared in `fetches`, and the files
/// must describe one edition: ordered `part`s or a single `whole` file, plus
/// at most one `cover`, one `catalogRecord`, one `annotations` file and one
/// `companionPdf`, each with a role and a unique well-formed key, and at most `maxFetchedFiles`
/// files in all.
///
/// # Arguments
///
/// * `fetch` - The guest's reply (untrusted).
/// * `media` - The plugin's declaration.
///
/// # Errors
///
/// Returns the first [`FetchError`] the reply breaks, checking the carrier
/// before the files.
pub fn validate_plain_fetch(fetch: &PlainFetch, media: &MediaSupport) -> Result<(), FetchError> {
    if fetch.media_kind == MediaKind::Unspecified {
        return Err(FetchError::UnspecifiedCarrier);
    }
    if !media.fetches.contains(&fetch.media_kind) {
        return Err(FetchError::CarrierNotFetched(fetch.media_kind));
    }
    if fetch.files.len() > usize::try_from(MAX_FETCHED_FILES).unwrap_or(usize::MAX) {
        return Err(FetchError::TooManyFiles(fetch.files.len()));
    }
    let (mut parts, mut wholes, mut covers) = (0usize, 0usize, 0usize);
    let (mut records, mut annotations, mut pdfs) = (0usize, 0usize, 0usize);
    let mut keys = std::collections::HashSet::with_capacity(fetch.files.len());
    for (index, file) in fetch.files.iter().enumerate() {
        check_file_name(index, file, &mut keys)?;
        match file.role {
            FetchedFileRole::Unspecified => return Err(FetchError::UnspecifiedRole { index }),
            // An archive's audio entries become parts once the host
            // expands it.
            FetchedFileRole::Part | FetchedFileRole::Archive => parts += 1,
            FetchedFileRole::Whole => wholes += 1,
            FetchedFileRole::Cover => covers += 1,
            FetchedFileRole::CatalogRecord => records += 1,
            FetchedFileRole::Annotations => annotations += 1,
            FetchedFileRole::CompanionPdf => pdfs += 1,
        }
    }
    if wholes > 1 {
        return Err(FetchError::SecondWhole);
    }
    if covers > 1 {
        return Err(FetchError::SecondCover);
    }
    if records > 1 {
        return Err(FetchError::SecondCatalogRecord);
    }
    if annotations > 1 {
        return Err(FetchError::SecondAnnotations);
    }
    if pdfs > 1 {
        return Err(FetchError::SecondCompanionPdf);
    }
    match (parts, wholes) {
        (0, 0) => Err(FetchError::NoContent),
        (0, _) | (_, 0) => Ok(()),
        _ => Err(FetchError::PartsAndWhole),
    }
}

/// Checks the reply to a `fetchTitle` that asked for the store's records
/// only (`FetchOptions.recordsOnly`).
///
/// Every file must be a `catalogRecord` or an `annotations` file, at most
/// one of each, with a unique well-formed key. No file at all is a title
/// the store has no records of. The carrier says nothing here (there is no
/// audio) and is not checked.
///
/// # Arguments
///
/// * `fetch` - The guest's reply (untrusted).
///
/// # Errors
///
/// Returns the first [`FetchError`] the reply breaks, in file order.
pub fn validate_store_records(fetch: &PlainFetch) -> Result<(), FetchError> {
    let (mut records, mut annotations) = (0usize, 0usize);
    let mut keys = std::collections::HashSet::new();
    for (index, file) in fetch.files.iter().enumerate() {
        check_file_name(index, file, &mut keys)?;
        match file.role {
            FetchedFileRole::Unspecified => return Err(FetchError::UnspecifiedRole { index }),
            FetchedFileRole::CatalogRecord => records += 1,
            FetchedFileRole::Annotations => annotations += 1,
            FetchedFileRole::Part
            | FetchedFileRole::Archive
            | FetchedFileRole::Whole
            | FetchedFileRole::Cover
            | FetchedFileRole::CompanionPdf => return Err(FetchError::NotARecord { index }),
        }
        // Checked per file, so a long list ends at its first repeat.
        if records > 1 {
            return Err(FetchError::SecondCatalogRecord);
        }
        if annotations > 1 {
            return Err(FetchError::SecondAnnotations);
        }
    }
    Ok(())
}

/// Checks the key and validator of `file`, the reply's file at `index`, and
/// adds its key to `keys`, the ones before it.
///
/// # Errors
///
/// Returns why the key or the validator is refused.
fn check_file_name<'a>(
    index: usize,
    file: &'a crate::FetchedStream,
    keys: &mut std::collections::HashSet<&'a str>,
) -> Result<(), FetchError> {
    if !valid_fetch_key(&file.key) {
        return Err(FetchError::BadKey { index });
    }
    if !keys.insert(file.key.as_str()) {
        return Err(FetchError::DuplicateKey { index });
    }
    if file
        .validator
        .as_ref()
        .is_some_and(|v| v.len() > usize::try_from(MAX_FETCH_VALIDATOR_BYTES).unwrap_or(usize::MAX))
    {
        return Err(FetchError::ValidatorTooLong { index });
    }
    Ok(())
}

/// Whether `key` is a well-formed fetched-file key: 1 to
/// `maxFetchKeyBytes` bytes of `[a-z0-9-]`, and not a name Windows keeps
/// for a device (`con`, `prn`, `aux`, `nul`, `com0`-`com9`, `lpt0`-`lpt9`).
///
/// The host names a drained file after its key, with or without an
/// extension, and Windows opens a device for those names whatever
/// extension follows, so they are refused on every platform.
///
/// # Arguments
///
/// * `key` - A `FetchedStream.key` or `FetchResume.key` (untrusted).
///
/// # Returns
///
/// `true` when the key may name a file.
#[must_use]
pub fn valid_fetch_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= usize::try_from(MAX_FETCH_KEY_BYTES).unwrap_or(usize::MAX)
        && key
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !is_windows_device_name(key)
}

/// Whether `key` (already lowercase) is a name Windows keeps for a device.
///
/// # Arguments
///
/// * `key` - A candidate fetched-file key.
fn is_windows_device_name(key: &str) -> bool {
    match key.as_bytes() {
        b"con" | b"prn" | b"aux" | b"nul" => true,
        [b'c', b'o', b'm', digit] | [b'l', b'p', b't', digit] => digit.is_ascii_digit(),
        _ => false,
    }
}

/// Decodes an unpacked single-segment Cap'n Proto message whose root is a
/// `PlainFetch`, with a traversal budget derived from the input size.
///
/// The host decodes replies through the RPC layer; this byte entry point
/// lets the `plain_fetch` fuzz target drive the same reader and validator.
/// A standalone message has no capability table, so the file bodies are
/// not read and decode empty.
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
pub fn decode_plain_fetch_bytes(bytes: &[u8]) -> capnp::Result<PlainFetch> {
    let words = (bytes.len() / 8).saturating_add(16);
    let mut opts = capnp::message::ReaderOptions::new();
    opts.traversal_limit_in_words(Some(words));
    opts.nesting_limit(32);
    let reader = capnp::serialize::read_message(&mut std::io::Cursor::new(bytes), opts)?;
    crate::fetch_stream::read_plain_fetch_with(
        reader.get_root::<crate::plugin_capnp::plain_fetch::Reader<'_>>()?,
        false,
    )
}

/// Encodes `fetch` as an unpacked single-segment Cap'n Proto message, the
/// inverse of [`decode_plain_fetch_bytes`]. The file bodies become
/// capabilities, which a standalone message drops.
///
/// # Arguments
///
/// * `fetch` - The reply to encode.
///
/// # Returns
///
/// The message bytes.
///
/// # Errors
///
/// Returns the Cap'n Proto error the builder reports.
pub fn encode_plain_fetch_bytes(fetch: PlainFetch) -> capnp::Result<Vec<u8>> {
    let mut message = capnp::message::Builder::new_default();
    crate::fetch_stream::write_plain_fetch_with(
        message.init_root::<crate::plugin_capnp::plain_fetch::Builder<'_>>(),
        fetch,
        false,
    )?;
    Ok(capnp::serialize::write_message_to_words(&message))
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::*;
    use crate::FetchedStream;

    fn audio_store() -> MediaSupport {
        MediaSupport {
            work_kinds: vec![WorkKind::Book, WorkKind::Podcast],
            lists: vec![MediaKind::Audio],
            fetches: vec![MediaKind::Audio],
        }
    }

    #[test]
    fn storefronts_and_metadata_providers_must_declare() {
        assert!(validate_media_support(&audio_store(), true, false).is_ok());
        let empty = MediaSupport::default();
        assert_eq!(
            validate_media_support(&empty, true, false),
            Err(MediaError::Missing("workKinds"))
        );
        assert_eq!(
            validate_media_support(&empty, false, true),
            Err(MediaError::Missing("workKinds"))
        );
        assert!(validate_media_support(&empty, false, false).is_ok());
        assert_eq!(
            validate_media_support(&audio_store(), false, false),
            Err(MediaError::NotAllowed)
        );
    }

    #[test]
    fn declarations_name_real_kinds_and_fetch_only_what_they_list() {
        let mut m = audio_store();
        m.lists = Vec::new();
        assert_eq!(
            validate_media_support(&m, true, false),
            Err(MediaError::Missing("lists"))
        );
        let mut m = audio_store();
        m.work_kinds.push(WorkKind::Unspecified);
        assert_eq!(
            validate_media_support(&m, true, false),
            Err(MediaError::UnspecifiedInDeclaration("workKinds"))
        );
        let mut m = audio_store();
        m.fetches.push(MediaKind::Ebook);
        assert_eq!(
            validate_media_support(&m, true, false),
            Err(MediaError::FetchNotListed(MediaKind::Ebook))
        );
        assert_eq!(
            validate_media_support(&audio_store(), false, true),
            Err(MediaError::FetchWithoutStorefront)
        );
    }

    #[test]
    fn records_must_name_declared_kinds() {
        let m = audio_store();
        let ok = check_record_kinds(
            &m,
            WorkKind::Podcast,
            ExpressionKind::OriginalAudio,
            MediaKind::Audio,
        );
        assert!(ok.is_ok());
        assert_eq!(
            check_record_kinds(
                &m,
                WorkKind::Book,
                ExpressionKind::Unspecified,
                MediaKind::Audio
            ),
            Err(MediaError::UnspecifiedKind("expressionKind"))
        );
        assert_eq!(
            check_record_kinds(&m, WorkKind::Book, ExpressionKind::Text, MediaKind::Print),
            Err(MediaError::MediaKindNotDeclared(MediaKind::Print))
        );
    }

    #[test]
    fn order_and_repeats_do_not_change_a_declaration() {
        let mut b = audio_store();
        b.work_kinds.reverse();
        b.lists.push(MediaKind::Audio);
        assert!(same_media_support(&audio_store(), &b));
        b.fetches.clear();
        assert!(!same_media_support(&audio_store(), &b));
    }

    fn file(key: &str, role: FetchedFileRole) -> FetchedStream {
        FetchedStream {
            key: key.into(),
            role,
            ..FetchedStream::default()
        }
    }

    #[test]
    fn fetches_name_a_declared_carrier_and_one_edition() {
        let m = audio_store();
        let mut fetch = PlainFetch {
            media_kind: MediaKind::Audio,
            files: vec![
                file("1-mp3", FetchedFileRole::Part),
                file("2-mp3", FetchedFileRole::Part),
                file("cover-jpg", FetchedFileRole::Cover),
            ],
            ..PlainFetch::default()
        };
        assert_eq!(validate_plain_fetch(&fetch, &m), Ok(()));
        fetch.files.push(file("book-m4b", FetchedFileRole::Whole));
        assert_eq!(
            validate_plain_fetch(&fetch, &m),
            Err(FetchError::PartsAndWhole)
        );
        fetch.files.retain(|f| f.role != FetchedFileRole::Part);
        assert_eq!(validate_plain_fetch(&fetch, &m), Ok(()));
        fetch.files.push(file("b-jpg", FetchedFileRole::Cover));
        assert_eq!(
            validate_plain_fetch(&fetch, &m),
            Err(FetchError::SecondCover)
        );
        fetch.files = vec![file("cover-jpg", FetchedFileRole::Cover)];
        assert_eq!(validate_plain_fetch(&fetch, &m), Err(FetchError::NoContent));
        for bad in ["", "Part-1", "part_1", "../x", "a/b", &"k".repeat(65)] {
            fetch.files = vec![file(bad, FetchedFileRole::Whole)];
            assert_eq!(
                validate_plain_fetch(&fetch, &m),
                Err(FetchError::BadKey { index: 0 }),
                "{bad:?}"
            );
        }
        fetch.files = vec![
            file("part-1", FetchedFileRole::Part),
            file("part-1", FetchedFileRole::Part),
        ];
        assert_eq!(
            validate_plain_fetch(&fetch, &m),
            Err(FetchError::DuplicateKey { index: 1 })
        );
        fetch.files = vec![FetchedStream {
            validator: Some("v".repeat(257)),
            ..file("book", FetchedFileRole::Whole)
        }];
        assert_eq!(
            validate_plain_fetch(&fetch, &m),
            Err(FetchError::ValidatorTooLong { index: 0 })
        );
        let max = usize::try_from(crate::MAX_FETCHED_FILES).expect("fits");
        fetch.files = (0..=max)
            .map(|i| file(&format!("part-{i}"), FetchedFileRole::Part))
            .collect();
        assert_eq!(
            validate_plain_fetch(&fetch, &m),
            Err(FetchError::TooManyFiles(max + 1))
        );
        fetch.files.truncate(max);
        assert_eq!(validate_plain_fetch(&fetch, &m), Ok(()));
        fetch.files = vec![file("x", FetchedFileRole::Unspecified)];
        assert_eq!(
            validate_plain_fetch(&fetch, &m),
            Err(FetchError::UnspecifiedRole { index: 0 })
        );
        fetch.media_kind = MediaKind::Ebook;
        assert_eq!(
            validate_plain_fetch(&fetch, &m),
            Err(FetchError::CarrierNotFetched(MediaKind::Ebook))
        );
        fetch.media_kind = MediaKind::Unspecified;
        assert_eq!(
            validate_plain_fetch(&fetch, &m),
            Err(FetchError::UnspecifiedCarrier)
        );
    }

    #[test]
    fn a_fetch_carries_at_most_one_catalog_record_and_annotations_file() {
        let m = audio_store();
        let mut fetch = PlainFetch {
            media_kind: MediaKind::Audio,
            files: vec![
                file("book-m4b", FetchedFileRole::Whole),
                file("book-json", FetchedFileRole::CatalogRecord),
                file("clips-json", FetchedFileRole::Annotations),
            ],
            ..PlainFetch::default()
        };
        assert_eq!(validate_plain_fetch(&fetch, &m), Ok(()));
        fetch
            .files
            .push(file("again-json", FetchedFileRole::CatalogRecord));
        assert_eq!(
            validate_plain_fetch(&fetch, &m),
            Err(FetchError::SecondCatalogRecord)
        );
        fetch.files.pop();
        fetch
            .files
            .push(file("again-json", FetchedFileRole::Annotations));
        assert_eq!(
            validate_plain_fetch(&fetch, &m),
            Err(FetchError::SecondAnnotations)
        );
        // Companions alone are no edition.
        fetch.files = vec![file("book-json", FetchedFileRole::CatalogRecord)];
        assert_eq!(validate_plain_fetch(&fetch, &m), Err(FetchError::NoContent));
    }

    #[test]
    fn a_records_only_reply_carries_records_and_nothing_else() {
        let reply = |files| PlainFetch {
            files,
            ..PlainFetch::default()
        };
        let record = || file("book-json", FetchedFileRole::CatalogRecord);
        let clips = || file("clips-json", FetchedFileRole::Annotations);
        assert_eq!(validate_store_records(&reply(Vec::new())), Ok(()));
        assert_eq!(
            validate_store_records(&reply(vec![record(), clips()])),
            Ok(())
        );
        for role in [
            FetchedFileRole::Part,
            FetchedFileRole::Archive,
            FetchedFileRole::Whole,
            FetchedFileRole::Cover,
            FetchedFileRole::CompanionPdf,
        ] {
            assert_eq!(
                validate_store_records(&reply(vec![clips(), file("other", role)])),
                Err(FetchError::NotARecord { index: 1 }),
                "{role:?}"
            );
        }
        assert_eq!(
            validate_store_records(&reply(vec![file("x", FetchedFileRole::Unspecified)])),
            Err(FetchError::UnspecifiedRole { index: 0 })
        );
        assert_eq!(
            validate_store_records(&reply(vec![
                record(),
                file("again", FetchedFileRole::CatalogRecord)
            ])),
            Err(FetchError::SecondCatalogRecord)
        );
        assert_eq!(
            validate_store_records(&reply(vec![
                clips(),
                file("again", FetchedFileRole::Annotations)
            ])),
            Err(FetchError::SecondAnnotations)
        );
        assert_eq!(
            validate_store_records(&reply(vec![record(), clips(), clips()])),
            Err(FetchError::DuplicateKey { index: 2 })
        );
        assert_eq!(
            validate_store_records(&reply(vec![file("../x", FetchedFileRole::Annotations)])),
            Err(FetchError::BadKey { index: 0 })
        );
    }

    #[test]
    fn windows_device_names_are_no_fetch_keys() {
        for device in ["con", "prn", "aux", "nul", "com0", "com9", "lpt1", "lpt9"] {
            assert!(!valid_fetch_key(device), "{device}");
        }
        for fine in ["com10", "lpt", "con-1", "nul0", "cover", "part-0001"] {
            assert!(valid_fetch_key(fine), "{fine}");
        }
    }
}
