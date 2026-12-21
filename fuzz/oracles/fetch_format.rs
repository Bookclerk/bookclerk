//! Shared oracle for the `fetch_format` fuzz target and the
//! `bookclerk-plugin-abi` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is a file's role, the guest's `contentType` (or none) and the
//! file's first bytes, all guest-controlled. The invariants:
//!
//! - [`extension_for`] answers exactly what a separate table gives the
//!   content type's essence (the text before any `;`, trimmed, compared
//!   ignoring ASCII case), and MP4 audio is `m4b` exactly for the whole
//!   edition;
//! - [`sniff_extension`] answers exactly what a separate list of magic
//!   numbers, checked in order, gives the head, and reads no byte past
//!   [`SNIFF_HEAD_BYTES`];
//! - every answer is one of [`FETCHED_EXTENSIONS`], so acquire never sees a
//!   guest-chosen file extension.

use bookclerk_plugin_abi::{
    extension_for, sniff_extension, FetchedFileRole, FETCHED_EXTENSIONS, SNIFF_HEAD_BYTES,
};

/// Largest input worth reading: a short content type and a file head.
pub const MAX_INPUT_BYTES: usize = 512;

/// Every role, picked by the input's first byte.
const ROLES: [FetchedFileRole; 7] = [
    FetchedFileRole::Unspecified,
    FetchedFileRole::Part,
    FetchedFileRole::Whole,
    FetchedFileRole::Cover,
    FetchedFileRole::CatalogRecord,
    FetchedFileRole::Annotations,
    FetchedFileRole::Archive,
];

/// The content types the host knows, by essence, and their extension; `""`
/// stands for MP4 audio, named by the role.
const CONTENT_TYPES: &[(&str, &str)] = &[
    ("audio/mpeg", "mp3"),
    ("audio/mp3", "mp3"),
    ("audio/mp4", ""),
    ("audio/x-m4a", ""),
    ("audio/m4a", ""),
    ("audio/x-m4b", ""),
    ("audio/m4b", ""),
    ("audio/aac", "aac"),
    ("audio/aacp", "aac"),
    ("audio/flac", "flac"),
    ("audio/x-flac", "flac"),
    ("audio/ogg", "ogg"),
    ("audio/opus", "opus"),
    ("audio/wav", "wav"),
    ("audio/x-wav", "wav"),
    ("audio/wave", "wav"),
    ("audio/x-ms-wma", "wma"),
    ("audio/x-matroska", "mka"),
    ("audio/matroska", "mka"),
    ("audio/webm", "webm"),
    ("image/jpeg", "jpg"),
    ("image/png", "png"),
    ("image/webp", "webp"),
    ("application/json", "json"),
];

/// The MP4 audio extension the oracle expects for `role`.
fn mp4_for(role: FetchedFileRole) -> &'static str {
    if role == FetchedFileRole::Whole {
        "m4b"
    } else {
        "m4a"
    }
}

/// The oracle's answer for a content type.
fn expected_for_type(content_type: Option<&str>, role: FetchedFileRole) -> Option<&'static str> {
    let raw = content_type?;
    let essence = match raw.find(';') {
        Some(at) => &raw[..at],
        None => raw,
    }
    .trim();
    CONTENT_TYPES
        .iter()
        .find(|(known, _)| known.eq_ignore_ascii_case(essence))
        .map(|(_, ext)| if ext.is_empty() { mp4_for(role) } else { *ext })
}

/// The oracle's answer for a head: the first magic number that matches, in
/// the order the host checks them.
fn expected_for_head(head: &[u8], role: FetchedFileRole) -> Option<&'static str> {
    let head = &head[..head.len().min(SNIFF_HEAD_BYTES)];
    let has = |offset: usize, magic: &[u8]| {
        head.len() >= offset + magic.len() && &head[offset..offset + magic.len()] == magic
    };
    let ebml = has(0, &[0x1A, 0x45, 0xDF, 0xA3]);
    let says_webm = (0..head.len().saturating_sub(3)).any(|at| has(at, b"webm"));
    let rules: [(bool, &'static str); 11] = [
        (has(4, b"ftyp"), mp4_for(role)),
        (has(0, b"RIFF") && has(8, b"WAVE"), "wav"),
        (has(0, b"RIFF") && has(8, b"WEBP"), "webp"),
        (has(0, b"ID3"), "mp3"),
        (has(0, b"fLaC"), "flac"),
        (has(0, b"OggS") && has(28, b"OpusHead"), "opus"),
        (has(0, b"OggS"), "ogg"),
        (has(0, &[0x30, 0x26, 0xB2, 0x75]), "wma"),
        (ebml && says_webm, "webm"),
        (ebml, "mka"),
        (has(0, &[0xFF, 0xD8, 0xFF]), "jpg"),
    ];
    if let Some((_, ext)) = rules.iter().find(|(hit, _)| *hit) {
        return Some(ext);
    }
    if has(0, &[0x89, b'P', b'N', b'G']) {
        return Some("png");
    }
    if head.len() >= 2 && head[0] == 0xFF {
        let second = head[1];
        // Frame sync is the top bits of the second byte; ADTS AAC has the
        // four top bits set and layer bits (2 and 1) clear.
        if second >> 4 == 0xF && (second >> 1) & 0b11 == 0 {
            return Some("aac");
        }
        if second >> 5 == 0b111 {
            return Some("mp3");
        }
    }
    None
}

/// Checks one fuzz input against the oracle.
///
/// # Arguments
///
/// * `data` - Byte 0 picks the role and whether a content type is sent,
///   byte 1 the content type's length; then the content type (lossy UTF-8)
///   and the file's head.
pub fn check(data: &[u8]) {
    let data = &data[..data.len().min(MAX_INPUT_BYTES)];
    let pick = data.first().copied().unwrap_or(0);
    let role = ROLES[usize::from(pick & 0x07) % ROLES.len()];
    let type_len = usize::from(data.get(1).copied().unwrap_or(0) & 0x3F);
    let rest = data.get(2..).unwrap_or(&[]);
    let (type_bytes, head) = rest.split_at(type_len.min(rest.len()));
    let text = String::from_utf8_lossy(type_bytes);
    let content_type = (pick & 0x80 == 0).then_some(text.as_ref());

    let named = extension_for(content_type, role);
    assert_eq!(
        named,
        expected_for_type(content_type, role),
        "content type {content_type:?} as {role:?}"
    );
    let sniffed = sniff_extension(head, role);
    assert_eq!(
        sniffed,
        expected_for_head(head, role),
        "head {head:?} as {role:?}"
    );
    // Bytes past the head never change the answer.
    assert_eq!(
        sniffed,
        sniff_extension(&head[..head.len().min(SNIFF_HEAD_BYTES)], role)
    );
    for ext in [named, sniffed].into_iter().flatten() {
        assert!(
            FETCHED_EXTENSIONS.contains(&ext),
            "{ext} is not a host extension"
        );
    }
}
