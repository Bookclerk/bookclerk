//! Which folders a plugin may read from or be handed, judged on resolved
//! paths alone. The plugin host resolves the symlinks and names the folders;
//! nothing here touches the disk, so the fuzzer drives the same code the
//! host does (`fuzz/oracles/folder_rules.rs`).

use std::path::{Path, PathBuf};

/// The folders no plugin may reach, and the exceptions.
///
/// Every path, also those asked about, must be absolute, resolved and in one
/// comparison form: no `.` or `..`, and lower-cased where the file system
/// ignores case.
#[derive(Debug, Clone)]
pub struct FolderRules {
    /// Protected system folders.
    system: Vec<PathBuf>,
    /// Folders inside a protected system folder that stay reachable.
    holes: Vec<PathBuf>,
    /// Folders protected wherever they are, holes or not.
    always: Vec<PathBuf>,
    /// The files directory, unless it is or holds a system folder, which is
    /// then no folder of Bookclerk's own.
    own: Vec<PathBuf>,
}

/// The protected folder that keeps a path out of a plugin's reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderRefusal<'a> {
    /// The path is this folder or inside it.
    Inside(&'a Path),
    /// The path holds this folder.
    Holds(&'a Path),
}

impl FolderRules {
    /// Rules over these folders.
    ///
    /// # Arguments
    ///
    /// * `system` - The protected system folders.
    /// * `holes` - Folders inside those that stay reachable.
    /// * `always` - Folders protected even inside a hole or `files_dir`.
    /// * `files_dir` - Bookclerk's files directory, where it really is: this
    ///   lifts the protection of a system folder, so a name that may lead
    ///   elsewhere doesn't belong here.
    #[must_use]
    pub fn new(
        system: Vec<PathBuf>,
        holes: Vec<PathBuf>,
        always: Vec<PathBuf>,
        files_dir: Vec<PathBuf>,
    ) -> Self {
        let holds_system = files_dir
            .iter()
            .any(|dir| system.iter().any(|folder| folder.starts_with(dir)));
        Self {
            system,
            holes,
            always,
            own: if holds_system { Vec::new() } else { files_dir },
        }
    }

    /// Protects more folders wherever they are.
    ///
    /// # Arguments
    ///
    /// * `folders` - The folders or files.
    pub fn protect(&mut self, folders: Vec<PathBuf>) {
        self.always.extend(folders);
    }

    /// Judges a path the host is about to read for a plugin.
    ///
    /// # Arguments
    ///
    /// * `path` - The path.
    ///
    /// # Returns
    ///
    /// Why it is refused, or `None` when it may be read.
    #[must_use]
    pub fn refuse_read(&self, path: &Path) -> Option<FolderRefusal<'_>> {
        self.always_holding(path)
            .or_else(|| self.system_holding(path))
            .map(FolderRefusal::Inside)
    }

    /// Judges a folder the host is about to hand a plugin whole.
    ///
    /// Unlike [`Self::refuse_read`], a folder in the files directory is not
    /// refused for the system folder that one is under, and a folder that
    /// holds a protected one is refused.
    ///
    /// # Arguments
    ///
    /// * `folder` - The folder.
    ///
    /// # Returns
    ///
    /// Why it is refused, or `None` when it may be handed over.
    #[must_use]
    pub fn refuse_tree(&self, folder: &Path) -> Option<FolderRefusal<'_>> {
        let own = self.own.iter().any(|dir| folder.starts_with(dir));
        let inside = self
            .always_holding(folder)
            .or_else(|| self.system_holding(folder).filter(|_| !own));
        if let Some(protected) = inside {
            return Some(FolderRefusal::Inside(protected));
        }
        let system = self.system.iter().filter(|p| !self.in_hole(p));
        self.always
            .iter()
            .chain(system)
            .find(|p| p.starts_with(folder))
            .map(|p| FolderRefusal::Holds(p))
    }

    /// The always-protected folder `path` is inside.
    fn always_holding(&self, path: &Path) -> Option<&Path> {
        self.always
            .iter()
            .find(|p| path.starts_with(p))
            .map(PathBuf::as_path)
    }

    /// The system folder `path` is inside, unless a hole lets it through.
    fn system_holding(&self, path: &Path) -> Option<&Path> {
        if self.in_hole(path) {
            return None;
        }
        self.system
            .iter()
            .find(|p| path.starts_with(p))
            .map(PathBuf::as_path)
    }

    /// Whether `path` is inside one of the holes.
    fn in_hole(&self, path: &Path) -> bool {
        self.holes.iter().any(|hole| path.starts_with(hole))
    }
}
