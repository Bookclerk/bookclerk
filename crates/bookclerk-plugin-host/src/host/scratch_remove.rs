//! Removing paths under a guest's scratch folder without following links.
//!
//! A stopped `fetchTitle` leaves files in the guest's `TMPDIR`, and the host
//! removes them ([`super::source`]'s `FetchStop`). The guest process keeps
//! running while that happens and can still change its scratch, so a
//! removal that joined a relative path onto the scratch root would resolve
//! every parent component again, and a folder swapped for a link to a host
//! folder would point the removal outside the scratch.
//!
//! [`remove_under`] never resolves a component through a link or other
//! redirection: it opens every folder on the way with
//! [`crate::no_follow::Folder`] and removes the last component from there.

use std::path::{Component, Path};

use crate::no_follow::{not_plain, Folder};

/// Removes `relative`, a file, link or empty folder under `root`, without
/// following a link or other redirection in any component.
///
/// The last component is removed itself (a link, not its target). A folder
/// on the way that is a link, a junction or not a folder at all stops the
/// removal with an error and nothing is removed.
///
/// # Arguments
///
/// * `root` - the scratch folder; opened as given, so it must be the host's
///   own path and not one the guest can redirect.
/// * `relative` - the path to remove, relative to `root`, made of normal
///   components only.
///
/// # Errors
///
/// [`std::io::ErrorKind::InvalidInput`] for an empty path or one with a
/// root, prefix, `.` or `..` component; otherwise the error of the open or
/// removal that failed, including a component that turned out to be a
/// link.
pub(super) fn remove_under(root: &Path, relative: &Path) -> std::io::Result<()> {
    let mut names = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(name) => names.push(name),
            Component::Prefix(_)
            | Component::RootDir
            | Component::CurDir
            | Component::ParentDir => {
                return Err(not_plain(relative));
            }
        }
    }
    let Some((leaf, parents)) = names.split_last() else {
        return Err(not_plain(relative));
    };
    let mut folder = Folder::open_root(root)?;
    for name in parents {
        folder = folder.open_folder(name)?;
    }
    folder.remove(leaf)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Files, empty folders and links are removed; a link's target stays.
    #[test]
    fn removes_files_folders_and_links_themselves() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("a/b")).unwrap();
        std::fs::write(root.path().join("a/b/file.bin"), b"x").unwrap();
        std::fs::write(outside.path().join("target.bin"), b"keep").unwrap();

        remove_under(root.path(), Path::new("a/b/file.bin")).unwrap();
        remove_under(root.path(), Path::new("a/b")).unwrap();
        assert!(!root.path().join("a/b").exists());

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.path(), root.path().join("a/link")).unwrap();
            remove_under(root.path(), Path::new("a/link")).unwrap();
            assert!(root.path().join("a").exists());
            assert!(std::fs::symlink_metadata(root.path().join("a/link")).is_err());
            assert!(
                outside.path().join("target.bin").exists(),
                "the link goes, not its target"
            );
        }
    }

    /// A folder on the way that was swapped for a link to a folder outside
    /// the scratch stops the removal: nothing outside is touched.
    #[cfg(unix)]
    #[test]
    fn a_linked_parent_stops_the_removal() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir(outside.path().join("sub")).unwrap();
        std::fs::write(outside.path().join("victim.bin"), b"keep").unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("added")).unwrap();

        // `openat` with `O_NOFOLLOW | O_DIRECTORY` on a link answers
        // `ENOTDIR` on Linux and `ELOOP` elsewhere.
        let refused = [Some(libc::ELOOP), Some(libc::ENOTDIR)];
        let err = remove_under(root.path(), Path::new("added/victim.bin")).unwrap_err();
        assert!(refused.contains(&err.raw_os_error()), "{err}");
        let err = remove_under(root.path(), Path::new("added/sub")).unwrap_err();
        assert!(refused.contains(&err.raw_os_error()), "{err}");
        assert!(outside.path().join("victim.bin").exists());
        assert!(outside.path().join("sub").exists());
    }

    /// Only plain relative paths are accepted.
    #[test]
    fn refuses_paths_that_leave_the_root() {
        let root = tempfile::tempdir().unwrap();
        for path in ["", "../x", "a/../b", "./a"] {
            let err = remove_under(root.path(), Path::new(path)).unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput, "{path}");
        }
        let absolute = root.path().join("x");
        let err = remove_under(root.path(), &absolute).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
    }
}
