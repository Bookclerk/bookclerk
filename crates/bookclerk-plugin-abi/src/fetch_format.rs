//! The host's rules for naming a streamed file's format from what the guest
//! sent.
//!
//! A storefront's `fetchTitle` reply may give each file a `contentType`, and
//! the file's own first bytes come from the guest too. The host drain names
//! a drained file with the extension [`extension_for`] gives its content
//! type, or, when that names no format, the one [`sniff_extension`] reads
//! from its first [`SNIFF_HEAD_BYTES`] bytes. Acquire then reads the file's
//! format from that extension. Both are sans-IO, so the `fetch_format` fuzz
//! target drives the same code the drain runs.

use crate::FetchedFileRole;

/// Every extension the host names drained files with: what acquire reads a
/// fetched file's format from.
pub const FETCHED_EXTENSIONS: &[&str] = &[
    "mp3", "m4b", "m4a", "aac", "flac", "ogg", "opus", "wav", "wma", "mka", "webm", "jpg", "png",
    "webp", "json",
];

/// How many of a file's first bytes [`sniff_extension`] looks at; bytes past
/// it never change the answer.
pub const SNIFF_HEAD_BYTES: usize = 40;

/// The extension MP4 audio gets in a file of `role`: an `.m4b` as the whole
/// edition and an `.m4a` in any other role.
///
/// # Arguments
///
/// * `role` - The file's role in the reply.
fn mp4_extension(role: FetchedFileRole) -> &'static str {
    match role {
        FetchedFileRole::Whole => "m4b",
        FetchedFileRole::Unspecified
        | FetchedFileRole::Part
        | FetchedFileRole::Cover
        | FetchedFileRole::CatalogRecord
        | FetchedFileRole::Annotations
        | FetchedFileRole::Archive => "m4a",
    }
}

/// The extension for a file the guest says is `content_type`, from a fixed
/// list; `None` for a type the list does not hold, or none.
///
/// # Arguments
///
/// * `content_type` - The guest's `contentType` (untrusted); parameters
///   after `;`, surrounding whitespace and ASCII letter case are ignored.
/// * `role` - The file's role: MP4 audio is an `.m4b` as the whole edition
///   and an `.m4a` as a part.
///
/// # Returns
///
/// One of [`FETCHED_EXTENSIONS`], or `None`.
#[must_use]
pub fn extension_for(content_type: Option<&str>, role: FetchedFileRole) -> Option<&'static str> {
    let raw = content_type?;
    let essence = raw
        .split_once(';')
        .map_or(raw, |(head, _)| head)
        .trim()
        .to_ascii_lowercase();
    Some(match essence.as_str() {
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/mp4" | "audio/x-m4a" | "audio/m4a" | "audio/x-m4b" | "audio/m4b" => {
            mp4_extension(role)
        }
        "audio/aac" | "audio/aacp" => "aac",
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/ogg" => "ogg",
        "audio/opus" => "opus",
        "audio/wav" | "audio/x-wav" | "audio/wave" => "wav",
        "audio/x-ms-wma" => "wma",
        "audio/x-matroska" | "audio/matroska" => "mka",
        "audio/webm" => "webm",
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/webp" => "webp",
        "application/json" => "json",
        _ => return None,
    })
}

/// The extension a file's first bytes show, for a file the guest gave no
/// known content type; `None` when they match no format on the list.
///
/// MP4 audio is named by the file's role, whatever brand it carries, as
/// [`extension_for`] names it.
///
/// # Arguments
///
/// * `head` - The file's first bytes (untrusted); only the first
///   [`SNIFF_HEAD_BYTES`] are looked at.
/// * `role` - The file's role in the reply.
///
/// # Returns
///
/// One of [`FETCHED_EXTENSIONS`] other than `json`, or `None`.
#[must_use]
pub fn sniff_extension(head: &[u8], role: FetchedFileRole) -> Option<&'static str> {
    let head = head.get(..SNIFF_HEAD_BYTES).unwrap_or(head);
    let at = |offset: usize, magic: &[u8]| {
        offset
            .checked_add(magic.len())
            .and_then(|end| head.get(offset..end))
            == Some(magic)
    };
    if at(4, b"ftyp") {
        return Some(mp4_extension(role));
    }
    if at(0, b"RIFF") && at(8, b"WAVE") {
        return Some("wav");
    }
    if at(0, b"RIFF") && at(8, b"WEBP") {
        return Some("webp");
    }
    if at(0, b"ID3") {
        return Some("mp3");
    }
    if at(0, b"fLaC") {
        return Some("flac");
    }
    if at(0, b"OggS") {
        return Some(if at(28, b"OpusHead") { "opus" } else { "ogg" });
    }
    if at(0, &[0x30, 0x26, 0xB2, 0x75]) {
        return Some("wma");
    }
    if at(0, &[0x1A, 0x45, 0xDF, 0xA3]) {
        // An EBML header names its document type in its first few dozen
        // bytes: WebM says so, anything else is read as Matroska.
        return Some(if head.windows(4).any(|w| w == b"webm") {
            "webm"
        } else {
            "mka"
        });
    }
    if at(0, &[0xFF, 0xD8, 0xFF]) {
        return Some("jpg");
    }
    if at(0, &[0x89, b'P', b'N', b'G']) {
        return Some("png");
    }
    match head {
        // ADTS AAC (layer bits 00) before MPEG audio frames (layer bits set).
        [0xFF, second, ..] if second & 0xF6 == 0xF0 => Some("aac"),
        [0xFF, second, ..] if second & 0xE0 == 0xE0 => Some("mp3"),
        _ => None,
    }
}

#[cfg(test)]
// Test code: a failed assertion is the test failing, not a documented panic.
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::{extension_for, sniff_extension, FETCHED_EXTENSIONS};
    use crate::FetchedFileRole;

    #[test]
    fn content_types_map_to_extensions() {
        let part = FetchedFileRole::Part;
        for (content_type, ext) in [
            ("audio/mpeg", "mp3"),
            ("audio/aac", "aac"),
            ("audio/flac", "flac"),
            ("audio/ogg", "ogg"),
            ("audio/opus", "opus"),
            ("audio/wav", "wav"),
            ("audio/x-ms-wma", "wma"),
            ("audio/x-matroska", "mka"),
            ("audio/webm", "webm"),
            ("image/png", "png"),
            ("image/webp", "webp"),
            ("application/json", "json"),
            (" Audio/MPEG ; charset=x", "mp3"),
        ] {
            assert_eq!(
                extension_for(Some(content_type), part),
                Some(ext),
                "{content_type}"
            );
            assert!(FETCHED_EXTENSIONS.contains(&ext));
        }
        assert_eq!(
            extension_for(Some("audio/mp4"), FetchedFileRole::Whole),
            Some("m4b")
        );
        assert_eq!(extension_for(Some("audio/x-m4b"), part), Some("m4a"));
        assert_eq!(extension_for(Some("application/x-sh"), part), None);
        assert_eq!(extension_for(None, part), None);
    }

    #[test]
    fn magic_bytes_map_to_extensions() {
        let part = FetchedFileRole::Part;
        let mut opus = b"OggS".to_vec();
        opus.resize(28, 0);
        opus.extend_from_slice(b"OpusHead");
        for (head, ext) in [
            (&b"\0\0\0\x20ftypM4B "[..], Some("m4a")),
            (b"\0\0\0\x20ftypM4A ", Some("m4a")),
            (b"RIFF\0\0\0\0WAVE", Some("wav")),
            (b"RIFF\0\0\0\0WEBP", Some("webp")),
            (b"ID3\x04", Some("mp3")),
            (b"fLaC", Some("flac")),
            (b"OggS\0", Some("ogg")),
            (&opus, Some("opus")),
            (&[0x30, 0x26, 0xB2, 0x75], Some("wma")),
            (b"\x1aE\xdf\xa3\xa3B\x82\x88matroska", Some("mka")),
            (b"\x1aE\xdf\xa3\x9fB\x82\x84webm", Some("webm")),
            (&[0xFF, 0xD8, 0xFF, 0xE0], Some("jpg")),
            (b"\x89PNG", Some("png")),
            (&[0xFF, 0xF1], Some("aac")),
            (&[0xFF, 0xFB], Some("mp3")),
            (b"plain text", None),
            (b"", None),
        ] {
            assert_eq!(sniff_extension(head, part), ext, "{head:?}");
        }
        assert_eq!(
            sniff_extension(b"\0\0\0\x20ftypM4A ", FetchedFileRole::Whole),
            Some("m4b")
        );
    }
}
