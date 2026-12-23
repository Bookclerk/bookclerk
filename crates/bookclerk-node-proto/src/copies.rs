//! Taking a copy of an edition from the library that already holds it.
//!
//! A reader's page of the library's books says which editions the library
//! holds as processed audio ([`crate::WindowCopy`]). To take one, the
//! reader asks for it and downloads its files:
//!
//! 1. reader → library: [`crate::Body::CopyGrant`] naming the edition by
//!    its store listing (store, marketplace, product id). The frame names
//!    no person: the person is the asking node's owner.
//! 2. library → reader: [`crate::Body::CopyGranted`] with a copy id, a
//!    bearer token sealed to the node's box key ([`crate::seal_copy_token`]),
//!    what the copy is, and its files; or `error` with `refused` (the
//!    library does not trust the asker) or `not_found` (the person cannot
//!    take that edition, or the library holds no copy of it: one code for
//!    both, so the answer does not say which editions exist).
//! 3. the reader fetches each file with `GET` [`COPIES_PATH`]
//!    `<copy_id>/files/<n>` (`n` is the file's index in the answer),
//!    sending `Authorization:` [`COPY_AUTH_SCHEME`] ` <token>`. `Range` is
//!    honoured, so a broken download resumes.
//!
//! The library checks the token, the asker's standing and the person's
//! right to the edition again on every download, and the token ends after
//! [`CopyGrantedFrame::expires_in_secs`] seconds.

use serde::{Deserialize, Serialize};

use crate::catalog::{is_marketplace, is_product_id, is_store_id, CatalogRef};
use crate::frames::{is_storage_key, UploadProbe};
use crate::window::WindowCopy;

/// Path prefix of the download endpoint: the files of copy `<copy_id>`
/// are at `COPIES_PATH<copy_id>/files/<n>`.
pub const COPIES_PATH: &str = "/api/copies/v1/";

/// `Authorization` scheme of the download endpoint.
pub const COPY_AUTH_SCHEME: &str = "Bookclerk-Copy";

/// Most files one [`crate::Body::CopyGranted`] may list.
pub const MAX_COPY_FILES: usize = 1000;

/// Longest [`CopyFile::name`], in bytes.
pub const MAX_COPY_NAME_BYTES: usize = 512;

/// Longest a copy token may be stated to live, in seconds (one day).
pub const MAX_COPY_TOKEN_SECS: u64 = 24 * 60 * 60;

/// Largest [`CopyFile::size`] (1 TiB): above any audiobook file.
pub const MAX_COPY_FILE_BYTES: u64 = 1 << 40;

/// What a file of a copy is, as the library recorded it when it wrote the
/// file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CopyRole {
    /// The edition's primary audio file.
    Audio,
    /// One part of a multi-part audio edition.
    Part,
    /// One chapter file.
    Chapter,
    /// The companion PDF.
    Pdf,
    /// The cover image.
    Cover,
    /// A metadata sidecar.
    Sidecar,
    /// A transcript.
    Transcript,
    /// The ebook.
    Epub,
}

/// One file of a copy ([`crate::Body::CopyGranted`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CopyFile {
    /// The file's path below the title's folder on the library, `/`
    /// separated ([`crate::is_storage_key`], at most
    /// [`MAX_COPY_NAME_BYTES`]). The reader places it under its own
    /// naming, so this is a hint to what the file is, never a path to
    /// write to as given.
    pub name: String,
    /// What the file is.
    pub role: CopyRole,
    /// Exact size in bytes, at most [`MAX_COPY_FILE_BYTES`].
    pub size: u64,
    /// The media type the library's probe found, for a probed audio file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    /// What the library's probe found in an audio file; absent for other
    /// files and for audio it has not probed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<UploadProbe>,
    /// Where the file plays in the copy, from 1, for the primary audio
    /// ([`CopyRole::Audio`], always 1) and each part ([`CopyRole::Part`]).
    /// The library numbers them in the order its own player plays them, so
    /// a reader never infers order from names. A copy that lists parts
    /// numbers every audio file and part 1 to n ([`copy_tracks_problem`]);
    /// absent on every other file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<u32>,
}

impl CopyFile {
    /// True when the name is a relative path within its length limit, the
    /// size is within [`MAX_COPY_FILE_BYTES`], the media type (if stated)
    /// is a media type token and the probe (if stated) is well formed.
    #[must_use]
    pub fn is_well_formed(&self) -> bool {
        is_storage_key(&self.name)
            && self.name.len() <= MAX_COPY_NAME_BYTES
            && self.size <= MAX_COPY_FILE_BYTES
            && self
                .content_type
                .as_deref()
                .is_none_or(crate::window::is_media_type)
            && self.probe.as_ref().is_none_or(UploadProbe::is_well_formed)
    }
}

/// True for a copy id: a lowercase hyphenated UUID.
#[must_use]
pub fn is_copy_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(at, b)| match at {
            8 | 13 | 18 | 23 => b == b'-',
            _ => matches!(b, b'0'..=b'9' | b'a'..=b'f'),
        })
}

/// Why a [`crate::Body::CopyGrant`] is malformed, or `None`: a store id, a
/// marketplace (empty when the store has none) and a product id.
#[must_use]
pub fn copy_grant_problem(
    store: &str,
    marketplace: &str,
    product_id: &str,
) -> Option<&'static str> {
    if !is_store_id(store) {
        return Some("invalid_store");
    }
    if !marketplace.is_empty() && !is_marketplace(marketplace) {
        return Some("invalid_marketplace");
    }
    if !is_product_id(product_id) {
        return Some("invalid_product_id");
    }
    None
}

/// Most languages one [`crate::Body::CopyGrant`] may name: as many as
/// `output.languages` keeps.
pub const MAX_COPY_LANGUAGES: usize = 16;

/// Why the languages of a [`crate::Body::CopyGrant`] are malformed, or
/// `None`: at most [`MAX_COPY_LANGUAGES`], each a language code
/// ([`crate::is_probe_language`]).
#[must_use]
pub fn copy_languages_problem(languages: &[String]) -> Option<&'static str> {
    if languages.len() > MAX_COPY_LANGUAGES {
        return Some("too_many_languages");
    }
    if !languages
        .iter()
        .all(|language| crate::frames::is_probe_language(language))
    {
        return Some("invalid_language");
    }
    None
}

/// The languages of `kept` a `copy.grant` can carry
/// ([`copy_languages_problem`]), in order: a code the frame would be refused
/// for is left out rather than losing the whole request.
#[must_use]
pub fn copy_grant_languages(kept: &[String]) -> Vec<String> {
    kept.iter()
        .filter(|language| crate::frames::is_probe_language(language))
        .take(MAX_COPY_LANGUAGES)
        .cloned()
        .collect()
}

/// The fields of a [`crate::Body::CopyGranted`], borrowed for
/// [`copy_granted_problem`].
#[derive(Debug, Clone, Copy)]
pub struct CopyGrantedFrame<'a> {
    /// The copy id.
    pub copy_id: &'a str,
    /// The sealed token text.
    pub sealed_token: &'a str,
    /// Seconds the token stays valid.
    pub expires_in_secs: u64,
    /// What the copy is.
    pub copy: &'a WindowCopy,
    /// The copy's files.
    pub files: &'a [CopyFile],
}

/// Why a [`crate::Body::CopyGranted`] is malformed, or `None`: a copy id
/// ([`is_copy_id`]), a non-empty sealed token of base64url text, a life of
/// 1 to [`MAX_COPY_TOKEN_SECS`] seconds, a well-formed copy, and 1 to
/// [`MAX_COPY_FILES`] well-formed files with distinct names, exactly one
/// of them the primary audio ([`CopyRole::Audio`]), in a well-formed
/// playing order ([`copy_tracks_problem`]).
#[must_use]
pub fn copy_granted_problem(frame: &CopyGrantedFrame<'_>) -> Option<&'static str> {
    if !is_copy_id(frame.copy_id) {
        return Some("invalid_copy_id");
    }
    let token_ok = !frame.sealed_token.is_empty()
        && frame.sealed_token.len() <= 1024
        && frame
            .sealed_token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !token_ok {
        return Some("invalid_token");
    }
    if frame.expires_in_secs == 0 || frame.expires_in_secs > MAX_COPY_TOKEN_SECS {
        return Some("invalid_expiry");
    }
    if !frame.copy.is_well_formed() {
        return Some("invalid_copy");
    }
    if frame.files.is_empty() || frame.files.len() > MAX_COPY_FILES {
        return Some("invalid_files");
    }
    let mut names = std::collections::BTreeSet::new();
    let mut primaries = 0usize;
    for file in frame.files {
        if !file.is_well_formed() || !names.insert(file.name.as_str()) {
            return Some("invalid_files");
        }
        primaries += usize::from(file.role == CopyRole::Audio);
    }
    if primaries != 1 {
        return Some("invalid_files");
    }
    copy_tracks_problem(frame.files)
}

/// Why the playing order of `files` is malformed, or `None`.
///
/// Only the primary audio and parts carry a [`CopyFile::track`]. A copy
/// with no parts may leave the primary audio's out, and states 1 when it
/// gives one. A copy with parts numbers the primary audio 1 and its parts
/// 2 to n, each number once, so a reader can lay the files end to end
/// without reading their names.
#[must_use]
pub fn copy_tracks_problem(files: &[CopyFile]) -> Option<&'static str> {
    let mut audio = 0usize;
    let mut seen = std::collections::BTreeSet::new();
    for file in files {
        match file.role {
            CopyRole::Audio | CopyRole::Part => {
                audio += 1;
                if let Some(track) = file.track {
                    let first = file.role == CopyRole::Audio;
                    if track == 0 || first != (track == 1) || !seen.insert(track) {
                        return Some("invalid_tracks");
                    }
                }
            }
            CopyRole::Chapter
            | CopyRole::Pdf
            | CopyRole::Cover
            | CopyRole::Sidecar
            | CopyRole::Transcript
            | CopyRole::Epub => {
                if file.track.is_some() {
                    return Some("invalid_tracks");
                }
            }
        }
    }
    // Every number seen is distinct and at least 1, so `audio` of them
    // that are all at most `audio` are exactly 1 to `audio`.
    let numbered = seen.len() == audio
        && seen
            .last()
            .is_some_and(|&last| usize::try_from(last).is_ok_and(|last| last == audio));
    if audio > 1 && !numbered {
        return Some("invalid_tracks");
    }
    None
}

/// One file of a copy a branch offers its library
/// ([`crate::Body::CopyOffer`], [`crate::Body::CatalogOffer`]): what the file is, as the branch's own
/// acquire recorded it, and the digest the library checks the streamed
/// bytes against.
///
/// The branch names no storage key on the library: the library takes the
/// files through its own acquire, which names, tags and records them as a
/// store download (see `docs/adr/copy-sources.md`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OfferedFile {
    /// The file's path below the title's folder on the branch, `/`
    /// separated ([`crate::is_storage_key`], at most
    /// [`MAX_COPY_NAME_BYTES`]). Only its extension is read on the
    /// library; nothing is written to this path.
    pub name: String,
    /// What the file is.
    pub role: CopyRole,
    /// Exact size in bytes, at most [`crate::MAX_UPLOAD_FILE_BYTES`].
    pub size: u64,
    /// Lowercase hex SHA-256 of the content.
    pub sha256: String,
    /// The media type the branch's probe found, for a probed audio file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    /// What the branch's probe found in an audio file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<UploadProbe>,
    /// Where the file plays in the copy, from 1, under the rules of
    /// [`CopyFile::track`] ([`copy_tracks_problem`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<u32>,
    /// On the primary audio only: the chapters its store listed, for the
    /// whole copy, under the rules of [`offered_chapters_problem`]. The
    /// library uses them when the audio embeds none of its own (a branch
    /// that keeps the store's files untouched sends such audio). Empty when
    /// the branch knows none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chapters: Vec<OfferedChapter>,
}

/// One chapter of an offered copy ([`OfferedFile::chapters`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OfferedChapter {
    /// The chapter's title: 1 to [`MAX_CHAPTER_TITLE_BYTES`] bytes, not
    /// blank, no control characters.
    pub title: String,
    /// Where it starts, in milliseconds from the start of the copy's audio
    /// (its parts end to end), at most [`crate::MAX_PROBE_DURATION_MS`].
    pub start_ms: u64,
}

/// Most chapters an offer lists, as many as a library's chapter list holds.
pub const MAX_OFFERED_CHAPTERS: usize = 2000;

/// Longest [`OfferedChapter::title`], in bytes.
pub const MAX_CHAPTER_TITLE_BYTES: usize = 512;

/// Most bytes the titles of an offer's chapters have together, so the list
/// never crowds the files out of a frame ([`crate::MAX_FRAME_BYTES`]).
pub const MAX_OFFERED_CHAPTER_BYTES: usize = 64 * 1024;

/// Why an offer's chapter list is malformed, or `None`: at most
/// [`MAX_OFFERED_CHAPTERS`] chapters whose titles have at most
/// [`MAX_OFFERED_CHAPTER_BYTES`] together, each well-formed
/// ([`OfferedChapter`]), none starting before the one listed before it. An
/// empty list is well-formed.
#[must_use]
pub fn offered_chapters_problem(chapters: &[OfferedChapter]) -> Option<&'static str> {
    if chapters.len() > MAX_OFFERED_CHAPTERS {
        return Some("invalid_chapters");
    }
    let mut titles = 0usize;
    let mut after = 0u64;
    for chapter in chapters {
        let title = chapter.title.as_str();
        titles = titles.saturating_add(title.len());
        let well_formed = title.len() <= MAX_CHAPTER_TITLE_BYTES
            && !title.trim().is_empty()
            && !title.chars().any(char::is_control)
            && chapter.start_ms <= crate::MAX_PROBE_DURATION_MS
            && chapter.start_ms >= after;
        if !well_formed || titles > MAX_OFFERED_CHAPTER_BYTES {
            return Some("invalid_chapters");
        }
        after = chapter.start_ms;
    }
    None
}

impl OfferedFile {
    /// The file as a copy lists it, without its digest, for the rules a
    /// copy's files share ([`CopyFile::is_well_formed`],
    /// [`copy_tracks_problem`]).
    #[must_use]
    pub fn as_copy_file(&self) -> CopyFile {
        CopyFile {
            name: self.name.clone(),
            role: self.role,
            size: self.size,
            content_type: self.content_type.clone(),
            probe: self.probe.clone(),
            track: self.track,
        }
    }

    /// True when the file is a well-formed copy file
    /// ([`CopyFile::is_well_formed`]) of at most
    /// [`crate::MAX_UPLOAD_FILE_BYTES`] whose digest is lowercase hex
    /// SHA-256.
    #[must_use]
    pub fn is_well_formed(&self) -> bool {
        let digest_ok = self.sha256.len() == 64
            && self
                .sha256
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        digest_ok
            && self.size <= crate::MAX_UPLOAD_FILE_BYTES
            && self.as_copy_file().is_well_formed()
    }
}

/// Why a [`crate::Body::CopyOffer`] is malformed, or `None`: a non-empty
/// holding id of at most 128 bytes with no control character, and
/// well-formed files: 1 to [`crate::MAX_UPLOAD_FILES`] of them
/// ([`OfferedFile::is_well_formed`]) with distinct names, exactly one the
/// primary audio, in a well-formed playing order, with well-formed chapters
/// if any ([`offered_chapters_problem`]).
#[must_use]
pub fn copy_offer_problem(holding_id: &str, files: &[OfferedFile]) -> Option<&'static str> {
    if holding_id.is_empty() || holding_id.len() > 128 || holding_id.chars().any(char::is_control) {
        return Some("invalid_holding");
    }
    offered_files_problem(files)
}

/// Why a [`crate::Body::CatalogOffer`] is malformed, or `None`: a
/// well-formed catalog reference ([`CatalogRef::is_well_formed`]), and
/// well-formed files, as [`copy_offer_problem`] wants them.
#[must_use]
pub fn catalog_offer_problem(
    reference: &CatalogRef,
    files: &[OfferedFile],
) -> Option<&'static str> {
    if !reference.is_well_formed() {
        return Some("unknown_title");
    }
    offered_files_problem(files)
}

/// Why the files of an offer are malformed, or `None`: 1 to
/// [`crate::MAX_UPLOAD_FILES`] well-formed files
/// ([`OfferedFile::is_well_formed`]) with distinct names, exactly one of
/// them the primary audio ([`CopyRole::Audio`]), in a well-formed playing
/// order ([`copy_tracks_problem`]), and only the primary audio with
/// chapters, well-formed ones ([`offered_chapters_problem`]).
fn offered_files_problem(files: &[OfferedFile]) -> Option<&'static str> {
    if files.is_empty() || files.len() > crate::MAX_UPLOAD_FILES {
        return Some("invalid_files");
    }
    let mut names = std::collections::BTreeSet::new();
    let mut primaries = 0usize;
    for file in files {
        if !file.is_well_formed() || !names.insert(file.name.as_str()) {
            return Some("invalid_files");
        }
        primaries += usize::from(file.role == CopyRole::Audio);
        if file.role != CopyRole::Audio && !file.chapters.is_empty() {
            return Some("invalid_chapters");
        }
        if let Some(problem) = offered_chapters_problem(&file.chapters) {
            return Some(problem);
        }
    }
    if primaries != 1 {
        return Some("invalid_files");
    }
    let listed: Vec<CopyFile> = files.iter().map(OfferedFile::as_copy_file).collect();
    copy_tracks_problem(&listed)
}

/// What a download's `Range` header asks for ([`parse_copy_range`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyRange {
    /// The whole file (answer 200): no usable range was named.
    Whole,
    /// `length` bytes from `offset` (answer 206); `length` is at least 1
    /// and the range lies within the file.
    Part {
        /// First byte.
        offset: u64,
        /// Number of bytes.
        length: u64,
    },
    /// A well-formed range that starts at or past the end of the file
    /// (answer 416).
    Unsatisfiable,
}

/// Reads the `Range` header of a download of a file of `size` bytes.
///
/// One byte range is honoured: `bytes=A-B` (clamped to the file's end),
/// `bytes=A-` and the suffix form `bytes=-N` (the last `N` bytes). Each
/// number is 1 to 19 decimal digits. Anything else (another unit, several
/// ranges, spaces, signs, `A` past `B`) is ignored and reads the whole
/// file, as HTTP allows a server to do.
#[must_use]
pub fn parse_copy_range(header: &str, size: u64) -> CopyRange {
    /// 1 to 19 ASCII digits as a number.
    fn number(text: &str) -> Option<u64> {
        (!text.is_empty() && text.len() <= 19 && text.bytes().all(|b| b.is_ascii_digit()))
            .then(|| text.parse().ok())
            .flatten()
    }
    let Some((first, last)) = header
        .strip_prefix("bytes=")
        .and_then(|spec| spec.split_once('-'))
    else {
        return CopyRange::Whole;
    };
    match (first.is_empty(), last.is_empty()) {
        (true, true) => CopyRange::Whole,
        (true, false) => match number(last) {
            None => CopyRange::Whole,
            Some(0) => CopyRange::Unsatisfiable,
            Some(_) if size == 0 => CopyRange::Unsatisfiable,
            Some(suffix) => {
                let length = suffix.min(size);
                CopyRange::Part {
                    offset: size - length,
                    length,
                }
            }
        },
        (false, open) => {
            let Some(offset) = number(first) else {
                return CopyRange::Whole;
            };
            let end = if open {
                None
            } else {
                match number(last) {
                    Some(end) if end >= offset => Some(end),
                    _ => return CopyRange::Whole,
                }
            };
            if offset >= size {
                return CopyRange::Unsatisfiable;
            }
            let last_byte = end.map_or(size - 1, |end| end.min(size - 1));
            CopyRange::Part {
                offset,
                length: last_byte - offset + 1,
            }
        }
    }
}

/// Longest head of a download's answer a reader takes, in bytes: the
/// status line and headers, before the blank line.
pub const MAX_COPY_ANSWER_HEAD_BYTES: usize = 16 * 1024;

/// Finds where the head of a download's answer ends in the bytes
/// received so far, however the library's writes were cut into reads.
///
/// The head ends before the first blank line (CRLF CRLF). A reader calls
/// this on everything it has received after each read: the head is the
/// first `n` bytes, [`parse_copy_answer`] reads it, and the body starts
/// four bytes after it. The answer depends only on the bytes, never on
/// where the reads fell: once it is `Some(n)` or an error it stays that
/// for every longer run of the same bytes.
///
/// # Returns
///
/// `Ok(Some(n))` when the head is the first `n` bytes, `Ok(None)` when
/// the blank line has not arrived yet and still may.
///
/// # Errors
///
/// Returns a short reason when the head would be longer than
/// [`MAX_COPY_ANSWER_HEAD_BYTES`].
pub fn copy_answer_head_end(received: &[u8]) -> Result<Option<usize>, &'static str> {
    match received.windows(4).position(|run| run == b"\r\n\r\n") {
        Some(at) if at <= MAX_COPY_ANSWER_HEAD_BYTES => Ok(Some(at)),
        Some(_) => Err("head_too_long"),
        // A blank line that has not started within the limit never ends
        // a head short enough.
        None if received.len() >= MAX_COPY_ANSWER_HEAD_BYTES + 4 => Err("head_too_long"),
        None => Ok(None),
    }
}

/// What the head of a download's answer says follows it
/// ([`parse_copy_answer`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyAnswer {
    /// `length` bytes of the file follow, from byte `offset` to its end:
    /// `offset + length` is the file's size, and `offset` is 0 or the
    /// byte the reader asked to resume from.
    Body {
        /// First byte of the file the body holds.
        offset: u64,
        /// Number of bytes that follow.
        length: u64,
    },
    /// The library answered with this status and no file bytes: a refusal
    /// (401, 404), an unsatisfiable range (416) or a fault.
    Status(u16),
}

/// Reads the head of the answer to a download of a file of `size` bytes
/// that asked for the bytes from `asked_from` on (0 for the whole file).
///
/// `head` is the status line and the headers, each line ended by CRLF or
/// the end of the head, without the blank line that ends it. A reader
/// writes the body where this says, so the head must state exactly the
/// bytes that were asked for:
///
/// - `200` with `Content-Length` equal to `size`: the whole file, also
///   when a range was asked for (a server may ignore one);
/// - `206` with `Content-Range: bytes <asked_from>-<size - 1>/<size>` and
///   the matching `Content-Length`, only when `asked_from` is above 0 and
///   inside the file;
/// - any other status from 100 to 599: no file bytes. A `416` that
///   states a `Content-Range` must state the unsatisfied form,
///   `bytes */<size>`.
///
/// A header's name is an HTTP token (letters, digits and
/// ``!#$%&'*+-.^_`|~``).
///
/// # Errors
///
/// Returns a short reason when the head is longer than
/// [`MAX_COPY_ANSWER_HEAD_BYTES`], is not printable ASCII lines, has no
/// `HTTP/1.x` status line, states a transfer encoding, repeats or
/// misstates `Content-Length` or `Content-Range`, or answers `200` or
/// `206` with other bytes than the ones asked for.
pub fn parse_copy_answer(
    head: &[u8],
    asked_from: u64,
    size: u64,
) -> Result<CopyAnswer, &'static str> {
    /// 1 to 19 ASCII digits as a number.
    fn number(text: &str) -> Option<u64> {
        (!text.is_empty() && text.len() <= 19 && text.bytes().all(|b| b.is_ascii_digit()))
            .then(|| text.parse().ok())
            .flatten()
    }
    /// True for a byte of an HTTP token (RFC 9110 `tchar`).
    fn token_byte(byte: u8) -> bool {
        byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte)
    }
    if head.len() > MAX_COPY_ANSWER_HEAD_BYTES {
        return Err("head_too_long");
    }
    if !head
        .iter()
        .all(|byte| matches!(byte, b' '..=b'~' | b'\r' | b'\n' | b'\t'))
    {
        return Err("head_not_text");
    }
    let text = std::str::from_utf8(head).map_err(|_| "head_not_text")?;
    let mut lines = text.split("\r\n");
    let status_line = lines.next().unwrap_or_default();
    let status = Some(status_line)
        .filter(|line| !line.contains(['\r', '\n']))
        .ok_or("bad_status_line")?
        .strip_prefix("HTTP/1.")
        .and_then(|rest| rest.strip_prefix(['0', '1']))
        .and_then(|rest| rest.strip_prefix(' '))
        .and_then(|rest| {
            rest.get(..3)
                .map(|code| (code, rest.get(3..).unwrap_or("")))
        })
        .filter(|(_, reason)| reason.is_empty() || reason.starts_with(' '))
        .and_then(|(code, _)| number(code))
        .and_then(|code| u16::try_from(code).ok())
        .filter(|code| (100..=599).contains(code))
        .ok_or("bad_status_line")?;
    let mut length = None;
    let mut range = None;
    for line in lines {
        if line.contains(['\r', '\n']) {
            return Err("bad_header_line");
        }
        let (name, value) = line.split_once(':').ok_or("bad_header_line")?;
        if name.is_empty() || !name.bytes().all(token_byte) {
            return Err("bad_header_line");
        }
        let value = value.trim_matches([' ', '\t']);
        if name.eq_ignore_ascii_case("transfer-encoding") {
            return Err("transfer_encoding");
        } else if name.eq_ignore_ascii_case("content-length") {
            if length.is_some() {
                return Err("bad_content_length");
            }
            length = Some(number(value).ok_or("bad_content_length")?);
        } else if name.eq_ignore_ascii_case("content-range") {
            if range.is_some() {
                return Err("bad_content_range");
            }
            range = Some(value);
        }
    }
    match status {
        200 => {
            if range.is_some() {
                return Err("bad_content_range");
            }
            if length != Some(size) {
                return Err("bad_content_length");
            }
            Ok(CopyAnswer::Body {
                offset: 0,
                length: size,
            })
        }
        206 => {
            if asked_from == 0 || asked_from >= size {
                return Err("unasked_range");
            }
            let (first, last, total) = range
                .and_then(|value| value.strip_prefix("bytes "))
                .and_then(|spec| spec.split_once('/'))
                .and_then(|(span, total)| {
                    let (first, last) = span.split_once('-')?;
                    Some((number(first)?, number(last)?, number(total)?))
                })
                .ok_or("bad_content_range")?;
            if first != asked_from || total != size || last != size - 1 {
                return Err("bad_content_range");
            }
            let rest = size - asked_from;
            if length != Some(rest) {
                return Err("bad_content_length");
            }
            Ok(CopyAnswer::Body {
                offset: asked_from,
                length: rest,
            })
        }
        416 => {
            let stated = range.map(|value| {
                value
                    .strip_prefix("bytes */")
                    .and_then(number)
                    .ok_or("bad_content_range")
            });
            stated.transpose()?;
            Ok(CopyAnswer::Status(416))
        }
        other => Ok(CopyAnswer::Status(other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An offered file named `name` with `role` and `track`.
    fn offered(name: &str, role: CopyRole, track: Option<u32>) -> OfferedFile {
        OfferedFile {
            name: name.into(),
            role,
            size: 10,
            sha256: "a".repeat(64),
            content_type: None,
            probe: None,
            track,
            chapters: Vec::new(),
        }
    }

    /// An offer's chapters go on the primary audio, in order, each with a
    /// title, within the caps.
    #[test]
    fn offered_chapters_are_checked() {
        let chapter = |title: &str, start_ms: u64| OfferedChapter {
            title: title.into(),
            start_ms,
        };
        let with = |chapters: Vec<OfferedChapter>| {
            let audio = OfferedFile {
                chapters,
                ..offered("T.m4b", CopyRole::Audio, Some(1))
            };
            copy_offer_problem("h", &[audio])
        };
        assert_eq!(
            with(vec![
                chapter("One", 0),
                chapter("One, again", 0),
                chapter(&"é".repeat(256), crate::MAX_PROBE_DURATION_MS),
            ]),
            None
        );
        for bad in [
            vec![chapter("Two", 5), chapter("One", 4)],
            vec![chapter(" ", 0)],
            vec![chapter("a\nb", 0)],
            vec![chapter(&"x".repeat(513), 0)],
            vec![chapter("Late", crate::MAX_PROBE_DURATION_MS + 1)],
            vec![chapter("x", 0); MAX_OFFERED_CHAPTERS + 1],
            vec![chapter(&"x".repeat(512), 0); 129],
        ] {
            assert_eq!(with(bad), Some("invalid_chapters"));
        }
        assert_eq!(with(vec![chapter(&"x".repeat(512), 0); 128]), None);
        assert_eq!(with(vec![chapter("x", 0); MAX_OFFERED_CHAPTERS]), None);
        let on_cover = OfferedFile {
            chapters: vec![chapter("One", 0)],
            ..offered("T.jpg", CopyRole::Cover, None)
        };
        assert_eq!(
            copy_offer_problem("h", &[offered("T.m4b", CopyRole::Audio, None), on_cover]),
            Some("invalid_chapters")
        );
        // Without chapters the field is left out, as before it existed.
        let plain = serde_json::to_string(&offered("T.m4b", CopyRole::Audio, None)).unwrap();
        assert!(!plain.contains("chapters"));
    }

    /// An offer needs a holding, one primary audio, distinct well-formed
    /// names, lowercase digests, sizes within an upload's, and the playing
    /// order a copy's files keep.
    #[test]
    fn a_copy_offer_is_checked_as_a_copy_is() {
        let audio = offered("T.m4b", CopyRole::Audio, Some(1));
        let cover = offered("T.jpg", CopyRole::Cover, None);
        assert_eq!(
            copy_offer_problem("h", &[audio.clone(), cover.clone()]),
            None
        );
        assert_eq!(
            copy_offer_problem("", std::slice::from_ref(&audio)),
            Some("invalid_holding")
        );
        assert_eq!(
            copy_offer_problem("h\n", std::slice::from_ref(&audio)),
            Some("invalid_holding")
        );
        assert_eq!(copy_offer_problem("h", &[]), Some("invalid_files"));
        assert_eq!(
            copy_offer_problem("h", std::slice::from_ref(&cover)),
            Some("invalid_files")
        );
        assert_eq!(
            copy_offer_problem("h", &[audio.clone(), audio.clone()]),
            Some("invalid_files")
        );
        let upper = OfferedFile {
            sha256: "A".repeat(64),
            ..audio.clone()
        };
        assert_eq!(copy_offer_problem("h", &[upper]), Some("invalid_files"));
        let huge = OfferedFile {
            size: crate::MAX_UPLOAD_FILE_BYTES + 1,
            ..audio.clone()
        };
        assert_eq!(copy_offer_problem("h", &[huge]), Some("invalid_files"));
        let escaping = offered("../T.m4b", CopyRole::Audio, None);
        assert_eq!(copy_offer_problem("h", &[escaping]), Some("invalid_files"));
        let part = offered("T - 02.m4b", CopyRole::Part, Some(2));
        assert_eq!(copy_offer_problem("h", &[audio.clone(), part]), None);
        let unnumbered = offered("T - 02.m4b", CopyRole::Part, None);
        assert_eq!(
            copy_offer_problem("h", &[audio.clone(), unnumbered]),
            Some("invalid_tracks")
        );
        let too_many: Vec<OfferedFile> = std::iter::once(audio)
            .chain(
                (0..crate::MAX_UPLOAD_FILES)
                    .map(|n| offered(&format!("c{n}.jpg"), CopyRole::Cover, None)),
            )
            .collect();
        assert_eq!(copy_offer_problem("h", &too_many), Some("invalid_files"));
    }

    /// A catalog offer names a well-formed catalog reference and offers
    /// files under the rules of a job's copy offer.
    #[test]
    fn a_catalog_offer_is_checked_as_a_copy_offer_is() {
        let reference = |store: &str, product_id: &str, marketplace: &str| CatalogRef {
            store: store.into(),
            product_id: product_id.into(),
            marketplace: marketplace.into(),
        };
        let audio = offered("T.m4b", CopyRole::Audio, Some(1));
        let cover = offered("T.jpg", CopyRole::Cover, None);
        let good = reference("audible", "B1", "us");
        assert_eq!(
            catalog_offer_problem(&good, &[audio.clone(), cover.clone()]),
            None
        );
        assert_eq!(
            catalog_offer_problem(
                &reference("audible", "B1", ""),
                std::slice::from_ref(&audio)
            ),
            None
        );
        for bad in [
            reference("", "B1", "us"),
            reference("Audible", "B1", "us"),
            reference("audible", "", "us"),
            reference("audible", " B1", "us"),
            reference("audible", "B1", "US"),
        ] {
            assert_eq!(
                catalog_offer_problem(&bad, std::slice::from_ref(&audio)),
                Some("unknown_title"),
                "{bad:?}"
            );
        }
        assert_eq!(catalog_offer_problem(&good, &[]), Some("invalid_files"));
        assert_eq!(
            catalog_offer_problem(&good, std::slice::from_ref(&cover)),
            Some("invalid_files")
        );
        let unnumbered = offered("T - 02.m4b", CopyRole::Part, None);
        assert_eq!(
            catalog_offer_problem(&good, &[audio, unnumbered]),
            Some("invalid_tracks")
        );
    }

    /// An offered file parses only with the fields it declares.
    #[test]
    fn an_offered_file_refuses_unknown_fields() {
        let json = format!(
            r#"{{"name":"T.m4b","role":"audio","size":1,"sha256":"{}","track":1}}"#,
            "a".repeat(64)
        );
        let file: OfferedFile = serde_json::from_str(&json).expect("parses");
        assert_eq!(file.track, Some(1));
        let extra = json.replace(r#""track":1"#, r#""track":1,"key":"x""#);
        assert!(serde_json::from_str::<OfferedFile>(&extra).is_err());
    }

    /// A well-formed primary audio file.
    fn audio(name: &str) -> CopyFile {
        CopyFile {
            track: None,
            name: name.into(),
            role: CopyRole::Audio,
            size: 10,
            content_type: Some("audio/mp4".into()),
            probe: Some(UploadProbe {
                bitrate_kbps: Some(125),
                lossless: false,
                source_store: Some("audible".into()),
                streams: Vec::new(),
            }),
        }
    }

    /// A well-formed copy.
    fn copy() -> WindowCopy {
        WindowCopy {
            source_store: None,
            content_type: "audio/mp4".into(),
            bitrate_kbps: None,
            lossless: false,
            version: "v1".into(),
        }
    }

    /// A copy id.
    const ID: &str = "6f1c2b7e-0d4a-4e8b-9a51-2c3d4e5f6a7b";

    #[test]
    fn grants_are_validated() {
        assert_eq!(copy_grant_problem("audible", "us", "B0TEST"), None);
        assert_eq!(copy_grant_problem("libro", "", "9780000000001"), None);
        assert_eq!(
            copy_grant_problem("Audible", "us", "B0TEST"),
            Some("invalid_store")
        );
        assert_eq!(
            copy_grant_problem("audible", "US!", "B0TEST"),
            Some("invalid_marketplace")
        );
        assert_eq!(
            copy_grant_problem("audible", "us", " "),
            Some("invalid_product_id")
        );
    }

    #[test]
    fn copy_ids_are_lowercase_uuids() {
        assert!(is_copy_id(ID));
        assert!(!is_copy_id(&ID.to_uppercase()));
        assert!(!is_copy_id(&ID[1..]));
        assert!(!is_copy_id(&ID.replace('-', "0")));
        assert!(!is_copy_id("../../../../../../../../../etc/pass"));
    }

    #[test]
    fn answers_are_validated() {
        let copy = copy();
        let files = vec![
            audio("Title.m4b"),
            CopyFile {
                track: None,
                name: "cover.jpg".into(),
                role: CopyRole::Cover,
                size: 0,
                content_type: None,
                probe: None,
            },
        ];
        let ok = CopyGrantedFrame {
            copy_id: ID,
            sealed_token: "abc-_09",
            expires_in_secs: 3600,
            copy: &copy,
            files: &files,
        };
        assert_eq!(copy_granted_problem(&ok), None);
        let bad = |change: &dyn Fn(&mut CopyGrantedFrame<'_>)| {
            let mut frame = ok;
            change(&mut frame);
            copy_granted_problem(&frame)
        };
        assert_eq!(bad(&|f| f.copy_id = "nope"), Some("invalid_copy_id"));
        assert_eq!(bad(&|f| f.sealed_token = ""), Some("invalid_token"));
        assert_eq!(bad(&|f| f.sealed_token = "a b"), Some("invalid_token"));
        assert_eq!(bad(&|f| f.expires_in_secs = 0), Some("invalid_expiry"));
        assert_eq!(
            bad(&|f| f.expires_in_secs = MAX_COPY_TOKEN_SECS + 1),
            Some("invalid_expiry")
        );
        let bad_copy = WindowCopy {
            version: String::new(),
            ..copy.clone()
        };
        let mut frame = ok;
        frame.copy = &bad_copy;
        assert_eq!(copy_granted_problem(&frame), Some("invalid_copy"));

        let with = |files: &[CopyFile]| {
            let mut frame = ok;
            frame.files = files;
            copy_granted_problem(&frame)
        };
        assert_eq!(with(&[]), Some("invalid_files"));
        // No primary, two primaries, a repeated name.
        assert_eq!(with(&files[1..]), Some("invalid_files"));
        assert_eq!(
            with(&[audio("a.m4b"), audio("b.m4b")]),
            Some("invalid_files")
        );
        assert_eq!(
            with(&[audio("a.m4b"), files[1].clone(), files[1].clone()]),
            Some("invalid_files")
        );
        // A name that leaves the folder, a size past the cap, a bad type,
        // a bad probe.
        for change in [
            (|f: &mut CopyFile| f.name = "../a.m4b".into()) as fn(&mut CopyFile),
            |f| f.name = format!("{}.m4b", "a".repeat(MAX_COPY_NAME_BYTES)),
            |f| f.size = MAX_COPY_FILE_BYTES + 1,
            |f| f.content_type = Some("Audio/MP4".into()),
            |f| f.probe.as_mut().unwrap().bitrate_kbps = Some(0),
        ] {
            let mut file = audio("a.m4b");
            change(&mut file);
            assert_eq!(with(&[file]), Some("invalid_files"));
        }
        let many: Vec<CopyFile> = std::iter::once(audio("a.m4b"))
            .chain((0..MAX_COPY_FILES).map(|n| CopyFile {
                track: None,
                name: format!("c/{n}.mp3"),
                role: CopyRole::Chapter,
                size: 1,
                content_type: None,
                probe: None,
            }))
            .collect();
        assert_eq!(with(&many), Some("invalid_files"));
        assert_eq!(with(&many[..MAX_COPY_FILES]), None);
    }

    #[test]
    fn playing_order_is_one_to_n() {
        /// A file of `role` at `track`.
        fn at(name: &str, role: CopyRole, track: Option<u32>) -> CopyFile {
            CopyFile {
                role,
                track,
                probe: None,
                content_type: None,
                ..audio(name)
            }
        }
        use CopyRole::{Audio, Cover, Part};
        // One audio file may leave its track out, or state 1.
        assert_eq!(copy_tracks_problem(&[at("a.m4b", Audio, None)]), None);
        assert_eq!(copy_tracks_problem(&[at("a.m4b", Audio, Some(1))]), None);
        assert_eq!(
            copy_tracks_problem(&[at("a.m4b", Audio, Some(2))]),
            Some("invalid_tracks")
        );
        // Parts are numbered after the primary, in any listed order.
        let parts = [
            at("a.mp3", Audio, Some(1)),
            at("c.mp3", Part, Some(3)),
            at("cover.jpg", Cover, None),
            at("b.mp3", Part, Some(2)),
        ];
        assert_eq!(copy_tracks_problem(&parts), None);
        for (index, track) in [
            (1, None),
            (1, Some(2)),
            (1, Some(4)),
            (1, Some(0)),
            (1, Some(1)),
            (0, Some(2)),
            (0, None),
            (2, Some(4)),
        ] {
            let mut files = parts.clone();
            files[index].track = track;
            assert_eq!(
                copy_tracks_problem(&files),
                Some("invalid_tracks"),
                "file {index} at {track:?}"
            );
        }
        // A cover never has a track, and the whole answer is checked.
        let copy = copy();
        let frame = CopyGrantedFrame {
            copy_id: ID,
            sealed_token: "abc",
            expires_in_secs: 60,
            copy: &copy,
            files: &parts,
        };
        assert_eq!(copy_granted_problem(&frame), None);
        let mut files = parts.clone();
        files[2].track = Some(4);
        let frame = CopyGrantedFrame {
            files: &files,
            ..frame
        };
        assert_eq!(copy_granted_problem(&frame), Some("invalid_tracks"));
    }

    #[test]
    fn ranges_are_read() {
        use CopyRange::{Part, Unsatisfiable, Whole};
        let part = |offset, length| Part { offset, length };
        for (header, size, want) in [
            ("bytes=0-", 10, part(0, 10)),
            ("bytes=3-", 10, part(3, 7)),
            ("bytes=3-5", 10, part(3, 3)),
            ("bytes=3-3", 10, part(3, 1)),
            ("bytes=3-99", 10, part(3, 7)),
            ("bytes=9-", 10, part(9, 1)),
            ("bytes=-4", 10, part(6, 4)),
            ("bytes=-99", 10, part(0, 10)),
            ("bytes=10-", 10, Unsatisfiable),
            ("bytes=10-12", 10, Unsatisfiable),
            ("bytes=-0", 10, Unsatisfiable),
            ("bytes=0-", 0, Unsatisfiable),
            ("bytes=-5", 0, Unsatisfiable),
            ("", 10, Whole),
            ("bytes=", 10, Whole),
            ("bytes=-", 10, Whole),
            ("bytes=5-3", 10, Whole),
            ("bytes=0-1,3-4", 10, Whole),
            ("bytes= 0-1", 10, Whole),
            ("bytes=+0-1", 10, Whole),
            ("bytes=0x1-", 10, Whole),
            ("items=0-1", 10, Whole),
            ("Bytes=0-1", 10, Whole),
            ("bytes=99999999999999999999-", 10, Whole),
            ("bytes=0-99999999999999999999", 10, Whole),
        ] {
            assert_eq!(parse_copy_range(header, size), want, "{header:?} of {size}");
        }
        assert_eq!(
            parse_copy_range("bytes=0-", u64::MAX),
            part(0, u64::MAX),
            "a file of any size"
        );
    }

    #[test]
    fn frames_round_trip() {
        let grant = crate::Frame::new(
            "1",
            crate::Body::CopyGrant {
                store: "libro".into(),
                marketplace: String::new(),
                product_id: "9780000000001".into(),
                languages: Vec::new(),
            },
        );
        let text = grant.to_text();
        assert_eq!(
            text,
            r#"{"v":1,"id":"1","type":"copy.grant","store":"libro","product_id":"9780000000001"}"#
        );
        assert_eq!(crate::Frame::parse(&text).unwrap(), grant);
        // Languages travel only when named, and are bounded.
        let asking = crate::Frame::new(
            "2",
            crate::Body::CopyGrant {
                store: "libro".into(),
                marketplace: String::new(),
                product_id: "9780000000001".into(),
                languages: vec!["es-MX".into(), "en".into()],
            },
        );
        let text = asking.to_text();
        assert!(text.ends_with(r#""languages":["es-MX","en"]}"#), "{text}");
        assert_eq!(crate::Frame::parse(&text).unwrap(), asking);
        assert_eq!(
            copy_languages_problem(&["es-MX".into(), "spa".into()]),
            None
        );
        for bad in ["", "-en", "e n", "é", &"x".repeat(36)] {
            assert_eq!(
                copy_languages_problem(&[bad.into()]),
                Some("invalid_language"),
                "{bad:?}"
            );
        }
        assert_eq!(
            copy_grant_languages(&["es".into(), "e s".into(), String::new(), "spa".into()]),
            ["es", "spa"]
        );
        assert_eq!(
            copy_grant_languages(&vec!["en".to_string(); MAX_COPY_LANGUAGES + 1]).len(),
            MAX_COPY_LANGUAGES
        );
        assert_eq!(
            copy_languages_problem(&vec!["en".to_string(); MAX_COPY_LANGUAGES + 1]),
            Some("too_many_languages")
        );
        let granted = crate::Frame::new(
            "1",
            crate::Body::CopyGranted {
                copy_id: ID.into(),
                sealed_token: "abc".into(),
                expires_in_secs: 3600,
                copy: copy(),
                files: vec![audio("Title.m4b")],
            },
        );
        assert_eq!(crate::Frame::parse(&granted.to_text()).unwrap(), granted);
    }

    #[test]
    fn files_are_written_without_absent_fields() {
        let file = CopyFile {
            track: None,
            name: "cover.jpg".into(),
            role: CopyRole::Cover,
            size: 3,
            content_type: None,
            probe: None,
        };
        assert_eq!(
            serde_json::to_string(&file).unwrap(),
            r#"{"name":"cover.jpg","role":"cover","size":3}"#
        );
        assert!(serde_json::from_str::<CopyFile>(
            r#"{"name":"a","role":"cover","size":3,"key":"x"}"#
        )
        .is_err());
        assert!(
            serde_json::from_str::<CopyFile>(r#"{"name":"a","role":"video","size":3}"#).is_err()
        );
    }

    #[test]
    fn a_download_answer_head_ends_at_the_first_blank_line_however_it_arrives() {
        let answer = b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nab\r\n\r\n";
        let head = b"HTTP/1.1 200 OK\r\nContent-Length: 4".len();
        for received in 0..=answer.len() {
            let want = (received >= head + 4).then_some(head);
            assert_eq!(copy_answer_head_end(&answer[..received]), Ok(want));
        }
        // The longest head is taken; one byte more is not, with or
        // without its blank line.
        let mut longest = vec![b'a'; MAX_COPY_ANSWER_HEAD_BYTES];
        assert_eq!(copy_answer_head_end(&longest), Ok(None));
        longest.extend_from_slice(b"\r\n\r");
        assert_eq!(copy_answer_head_end(&longest), Ok(None));
        longest.push(b'\n');
        assert_eq!(
            copy_answer_head_end(&longest),
            Ok(Some(MAX_COPY_ANSWER_HEAD_BYTES))
        );
        let mut over = vec![b'a'; MAX_COPY_ANSWER_HEAD_BYTES + 1];
        over.extend_from_slice(b"\r\n\r");
        assert_eq!(copy_answer_head_end(&over), Err("head_too_long"));
        over.push(b'\n');
        assert_eq!(copy_answer_head_end(&over), Err("head_too_long"));
    }

    #[test]
    fn a_download_answer_states_exactly_the_bytes_asked_for() {
        use CopyAnswer::{Body, Status};
        let body = |offset, length| Ok(Body { offset, length });
        for (head, from, size, want) in [
            ("HTTP/1.1 200 OK\r\nContent-Length: 10", 0, 10, body(0, 10)),
            ("HTTP/1.1 200 OK\r\ncontent-length:10", 4, 10, body(0, 10)),
            ("HTTP/1.0 200\r\nContent-Length: 0", 0, 0, body(0, 0)),
            (
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 4-9/10\r\nContent-Length: 6",
                4,
                10,
                body(4, 6),
            ),
            (
                "HTTP/1.1 401 Unauthorized\r\nContent-Length: 24",
                0,
                10,
                Ok(Status(401)),
            ),
            (
                "HTTP/1.1 416 Range Not Satisfiable",
                10,
                10,
                Ok(Status(416)),
            ),
            (
                "HTTP/1.1 200 OK\r\nContent-Length: 9",
                0,
                10,
                Err("bad_content_length"),
            ),
            ("HTTP/1.1 200 OK", 0, 10, Err("bad_content_length")),
            (
                "HTTP/1.1 200 OK\r\nContent-Length: 10\r\nContent-Length: 10",
                0,
                10,
                Err("bad_content_length"),
            ),
            (
                "HTTP/1.1 200 OK\r\nContent-Length: 10\r\nTransfer-Encoding: chunked",
                0,
                10,
                Err("transfer_encoding"),
            ),
            (
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 3-9/10\r\nContent-Length: 7",
                4,
                10,
                Err("bad_content_range"),
            ),
            (
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 4-8/10\r\nContent-Length: 5",
                4,
                10,
                Err("bad_content_range"),
            ),
            (
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 4-9/11\r\nContent-Length: 6",
                4,
                10,
                Err("bad_content_range"),
            ),
            (
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 4-9/10\r\nContent-Length: 5",
                4,
                10,
                Err("bad_content_length"),
            ),
            (
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-9/10\r\nContent-Length: 10",
                0,
                10,
                Err("unasked_range"),
            ),
            (
                "HTTP/2 200\r\nContent-Length: 10",
                0,
                10,
                Err("bad_status_line"),
            ),
            ("HTTP/1.1 2000 OK", 0, 10, Err("bad_status_line")),
            ("HTTP/1.1 099 Odd", 0, 10, Err("bad_status_line")),
            ("HTTP/1.1 200 OK\r\nno colon", 0, 10, Err("bad_header_line")),
            (
                "HTTP/1.1 200 OK\r\nBad(Name): x\r\nContent-Length: 10",
                0,
                10,
                Err("bad_header_line"),
            ),
            (
                "HTTP/1.1 200 OK\r\nX-Odd_Name.1: x\r\nContent-Length: 10",
                0,
                10,
                body(0, 10),
            ),
            (
                "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */10",
                10,
                10,
                Ok(Status(416)),
            ),
            (
                "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: invalid",
                10,
                10,
                Err("bad_content_range"),
            ),
            (
                "HTTP/1.1 200 OK\r\nContent-Length : 10",
                0,
                10,
                Err("bad_header_line"),
            ),
            (
                "HTTP/1.1 200 OK\nContent-Length: 10",
                0,
                10,
                Err("bad_status_line"),
            ),
            ("HTTP/1.1 200 OK\r\nX: \u{e9}", 0, 10, Err("head_not_text")),
        ] {
            assert_eq!(
                parse_copy_answer(head.as_bytes(), from, size),
                want,
                "{head:?} from {from} of {size}"
            );
        }
        let long = format!(
            "HTTP/1.1 200 OK\r\nX: {}",
            "a".repeat(MAX_COPY_ANSWER_HEAD_BYTES)
        );
        assert_eq!(
            parse_copy_answer(long.as_bytes(), 0, 10),
            Err("head_too_long")
        );
    }
}
