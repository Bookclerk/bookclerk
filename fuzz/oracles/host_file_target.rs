//! Shared oracle for the `host_file_target` fuzz target and the
//! `bookclerk-plugin-manifest` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is where an operator points a requested host file instead (the
//! consent form's "Read from" field, typed or from the system's picker),
//! parsed by [`HostPath::parse_target`] before the host checks the resolved
//! path. The invariants, against an independent restatement of the rules:
//!
//! - parsing never panics, and accepts exactly what [`restate`] accepts,
//!   with the same root and parts;
//! - an accepted target is rooted at `/` or a drive, never names a whole
//!   root, and has no empty, `.` or `..` part or one holding a colon,
//!   backslash or control character, so it cannot climb out of the folder
//!   it names;
//! - a protected target stays protected with any part appended, and a
//!   target the manifest parser also reads is judged the same by both.

use bookclerk_plugin_manifest::{HostPath, HostPathRoot, MAX_HOST_FILE_TARGET_LEN};

/// Largest input worth parsing: a little past the target cap.
pub const MAX_INPUT_BYTES: usize = MAX_HOST_FILE_TARGET_LEN + 64;

/// The rules restated: trimmed, at most the cap, `/`- or `X:`-rooted with
/// either separator, and every part usable.
fn restate(text: &str) -> Option<(HostPathRoot, Vec<String>)> {
    let text = text.trim();
    if text.is_empty() || text.len() > MAX_HOST_FILE_TARGET_LEN {
        return None;
    }
    let chars: Vec<char> = text.chars().collect();
    let separator = |c: char| c == '/' || c == '\\';
    let (root, rest): (HostPathRoot, String) = if separator(chars[0]) {
        (HostPathRoot::UnixRoot, chars[1..].iter().collect())
    } else if chars.len() >= 3
        && chars[0].is_ascii_alphabetic()
        && chars[1] == ':'
        && separator(chars[2])
    {
        (
            HostPathRoot::Drive(chars[0].to_ascii_uppercase()),
            chars[3..].iter().collect(),
        )
    } else {
        return None;
    };
    let parts: Vec<String> = rest.split(separator).map(str::to_string).collect();
    let usable = |part: &String| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && !part.contains(':')
            && !part.chars().any(char::is_control)
    };
    if !parts.iter().all(usable) {
        return None;
    }
    Some((root, parts))
}

/// Checks one input against the invariants.
///
/// # Panics
///
/// When an invariant does not hold.
pub fn check(data: &[u8]) {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let parsed = HostPath::parse_target(text);
    let want = restate(text);
    match (&parsed, &want) {
        (None, None) => return,
        (Some(path), Some((root, parts))) => {
            assert_eq!(path.root, *root, "root of {text:?}");
            assert_eq!(&path.parts, parts, "parts of {text:?}");
        }
        _ => panic!("parse_target {parsed:?} but the rules say {want:?} for {text:?}"),
    }
    let Some(path) = parsed else {
        return;
    };
    assert!(!path.parts.is_empty(), "a whole root: {text:?}");
    for part in &path.parts {
        assert!(
            part != ".." && part != "." && !part.contains(['/', '\\', ':']),
            "part {part:?} of {text:?}"
        );
    }
    if path.is_protected() {
        let mut deeper = path.clone();
        deeper.parts.push("inner".into());
        assert!(
            deeper.is_protected(),
            "{text:?} protected, one level in not"
        );
    }
    let forward = text.trim().replace('\\', "/");
    if let Some(manifest) = HostPath::parse(&forward) {
        assert_eq!(manifest, path, "manifest and target parse of {text:?}");
        assert_eq!(manifest.is_protected(), path.is_protected(), "{text:?}");
    }
}
