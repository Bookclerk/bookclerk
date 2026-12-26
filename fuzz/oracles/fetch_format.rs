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
//!   edition, and a companion PDF is `pdf` whatever type it claims;
//! - [`sniff_extension`] answers exactly what a separate list of magic
//!   numbers, checked in order, gives the head (an EBML header is WebM
//!   exactly when its `DocType` element, whole in the head, says `webm`),
//!   and reads no byte past
//!   [`SNIFF_HEAD_BYTES`];
//! - [`looks_like_pdf`] says yes exactly when a `%PDF-` found by a plain
//!   search of the whole input ends within the first 1024 bytes;
//! - every answer is one of [`FETCHED_EXTENSIONS`], so acquire never sees a
//!   guest-chosen file extension.

use bookclerk_plugin_abi::{
    extension_for, looks_like_pdf, sniff_extension, FetchedFileRole, FETCHED_EXTENSIONS,
    SNIFF_HEAD_BYTES,
};

/// Largest input worth reading: a short content type and a file head that
/// runs past the bytes the PDF check looks at.
pub const MAX_INPUT_BYTES: usize = 1200;

/// Every role, picked by the input's first byte.
const ROLES: [FetchedFileRole; 8] = [
    FetchedFileRole::Unspecified,
    FetchedFileRole::Part,
    FetchedFileRole::Whole,
    FetchedFileRole::Cover,
    FetchedFileRole::CatalogRecord,
    FetchedFileRole::Annotations,
    FetchedFileRole::Archive,
    FetchedFileRole::CompanionPdf,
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
    if role == FetchedFileRole::CompanionPdf {
        return Some("pdf");
    }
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

/// Reads an EBML variable-length integer at `at`: its length in bytes
/// (the position of the first set bit of its first byte, at most `max`)
/// and its value with that marker bit cleared.
fn read_vint(head: &[u8], at: usize, max: usize) -> Option<(usize, u64)> {
    let first = *head.get(at)?;
    let len = (1..=max).find(|len| first & (0x80 >> (len - 1)) != 0)?;
    let bytes = head.get(at..at.checked_add(len)?)?;
    let mut value = 0u64;
    for (index, byte) in bytes.iter().enumerate() {
        let byte = if index == 0 {
            byte & 0xFF_u8.checked_shr(u32::try_from(len).ok()?).unwrap_or(0)
        } else {
            *byte
        };
        value = value * 256 + u64::from(byte);
    }
    Some((len, value))
}

/// The `DocType` (element `0x4282`) among the EBML header's children,
/// when its element lies whole inside `head`.
fn doc_type(head: &[u8]) -> Option<&[u8]> {
    let (header_size_len, _) = read_vint(head, 4, 8)?;
    let mut at = 4 + header_size_len;
    loop {
        let (id_len, _) = read_vint(head, at, 4)?;
        let id = &head[at..at + id_len];
        let (size_len, size) = read_vint(head, at + id_len, 8)?;
        let body = at + id_len + size_len;
        let end = body.checked_add(usize::try_from(size).ok()?)?;
        if id == [0x42, 0x82] {
            return head.get(body..end);
        }
        at = end;
    }
}

/// The oracle's answer for a head: the first magic number that matches, in
/// the order the host checks them.
fn expected_for_head(head: &[u8], role: FetchedFileRole) -> Option<&'static str> {
    let head = &head[..head.len().min(SNIFF_HEAD_BYTES)];
    let has = |offset: usize, magic: &[u8]| {
        head.len() >= offset + magic.len() && &head[offset..offset + magic.len()] == magic
    };
    let ebml = has(0, &[0x1A, 0x45, 0xDF, 0xA3]);
    let says_webm = doc_type(head) == Some(&b"webm"[..]);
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
    let pdf_at =
        (0..head.len()).find(|&at| head[at..].starts_with(&[0x25, 0x50, 0x44, 0x46, 0x2D]));
    assert_eq!(
        looks_like_pdf(head),
        pdf_at.is_some_and(|at| at + 5 <= 1024),
        "PDF header in {head:?}"
    );
    for ext in [named, sniffed].into_iter().flatten() {
        assert!(
            FETCHED_EXTENSIONS.contains(&ext),
            "{ext} is not a host extension"
        );
    }
}
