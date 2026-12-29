//! Shared oracle for the `folder_rules` fuzz target and the
//! `bookclerk-config` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! An operator names the folder a storage plugin writes to, and the files a
//! plugin reads. The host resolves the path and [`FolderRules`] decides. The
//! input is one rule or question per line, a letter and a `/`-separated path:
//!
//! - `s` a system folder, `h` a hole in one, `a` an always-protected folder,
//!   `f` the files directory in one of its forms;
//! - any other letter: a path to judge.
//!
//! Empty, `.` and `..` parts are dropped, as resolving a path does. The
//! invariants, checked on lists of parts rather than on paths:
//!
//! - reading is refused exactly for what is in an always-protected folder,
//!   or in a system folder and no hole;
//! - handing a folder over is refused exactly for that, a files directory
//!   that holds no system folder counting as a hole, and for a folder that
//!   holds an always-protected folder or a system folder outside every hole;
//! - the folder a refusal names is a protected one, and is where the
//!   refusal says.

use std::path::PathBuf;

use bookclerk_config::{FolderRefusal, FolderRules};

/// Largest input worth checking.
pub const MAX_INPUT_BYTES: usize = 4096;

/// A path as its parts.
type Parts = Vec<String>;

/// The path with these parts.
fn path(parts: &Parts) -> PathBuf {
    PathBuf::from(format!("/{}", parts.join("/")))
}

/// Whether `inner` is `outer` or inside it.
fn within(inner: &Parts, outer: &Parts) -> bool {
    inner.len() >= outer.len() && inner.iter().zip(outer).all(|(a, b)| a == b)
}

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - The rules and the paths to judge, one per line.
///
/// # Panics
///
/// When the rules disagree with the oracle.
pub fn check(data: &[u8]) {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let text = String::from_utf8_lossy(data);
    let (mut system, mut holes, mut always) = (Vec::new(), Vec::new(), Vec::new());
    let (mut files, mut asked) = (Vec::new(), Vec::new());
    for line in text.lines() {
        let mut chars = line.chars();
        let kind = chars.next();
        let parts: Parts = chars
            .as_str()
            .trim()
            .split('/')
            // A Windows path reads these as separators, which no part holds.
            .map(|part| part.replace(['\\', ':', '\0'], "_"))
            .filter(|part| !part.is_empty() && part != "." && part != "..")
            .collect();
        match kind {
            Some('s') => system.push(parts),
            Some('h') => holes.push(parts),
            Some('a') => always.push(parts),
            Some('f') => files.push(parts),
            Some(_) => asked.push(parts),
            None => {}
        }
    }
    let paths = |list: &[Parts]| list.iter().map(path).collect::<Vec<_>>();
    // Half of the always-protected folders come later, as the host adds them.
    let (early, late) = always.split_at(always.len() / 2);
    let mut rules = FolderRules::new(paths(&system), paths(&holes), paths(early), paths(&files));
    rules.protect(paths(late));

    let any = |list: &[Parts], inner: &Parts| list.iter().any(|outer| within(inner, outer));
    let files_dir_counts = !files
        .iter()
        .any(|dir| system.iter().any(|s| within(s, dir)));
    for asked in &asked {
        let kept = any(&always, asked);
        let of_system = any(&system, asked) && !any(&holes, asked);
        let own = files_dir_counts && any(&files, asked);
        let holds = always.iter().any(|p| within(p, asked))
            || system.iter().any(|p| within(p, asked) && !any(&holes, p));

        let read = rules.refuse_read(&path(asked));
        assert_eq!(read.is_some(), kept || of_system, "reading {asked:?}");
        let tree = rules.refuse_tree(&path(asked));
        let inside = kept || (of_system && !own);
        assert_eq!(tree.is_some(), inside || holds, "handing over {asked:?}");
        for refusal in [read, tree].into_iter().flatten() {
            let named = |folder: &std::path::Path, down: bool| {
                always.iter().chain(&system).any(|p| {
                    path(p) == folder
                        && if down {
                            within(p, asked)
                        } else {
                            within(asked, p)
                        }
                })
            };
            match refusal {
                FolderRefusal::Inside(folder) => {
                    assert!(inside || Some(refusal) == read, "{asked:?} is not inside");
                    assert!(named(folder, false), "{asked:?} is not in {folder:?}");
                }
                FolderRefusal::Holds(folder) => {
                    assert!(!inside, "{asked:?} is inside a folder too");
                    assert!(named(folder, true), "{asked:?} does not hold {folder:?}");
                }
            }
        }
    }
}
