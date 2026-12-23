//! Starting with the computer: a branch's entry among the programs the
//! system starts when the person signs in.
//!
//! The app adds the entry the first time this computer is a branch and
//! removes it when it stops being one. In between the choice is the
//! person's: the tray's **Start at sign-in**, or the system's own list of
//! startup programs, turns it off, and the app never turns it back on by
//! itself. The system's list says what was chosen; [`ADDED_FILE`] in the
//! files directory only says that the app added its entry once, so a wiped
//! install starts over.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use tauri::{AppHandle, Manager as _};
use tauri_plugin_autostart::ManagerExt as _;

/// The argument the entry starts the app with: run as a branch in the
/// tray, without showing the window.
pub const BACKGROUND_ARG: &str = "--background";

/// The file in the files directory that says the entry was added once, and
/// so is the person's to turn on and off.
const ADDED_FILE: &str = "desktop.json";

/// What [`ADDED_FILE`] holds, for a person who opens it: the app only looks
/// whether the file is there.
const ADDED: &str = "{\"startup_entry_added\":true}\n";

/// The app's entry among the system's startup programs.
pub trait StartupEntry {
    /// Whether the system would start the app at sign-in now.
    ///
    /// # Errors
    ///
    /// Returns an error when the system's list cannot be read.
    fn is_on(&self) -> anyhow::Result<bool>;

    /// Adds the entry, or points it at this executable again.
    ///
    /// # Errors
    ///
    /// Returns an error when the system's list cannot be written.
    fn add(&self) -> anyhow::Result<()>;

    /// Removes the entry; without one there is nothing to do.
    ///
    /// # Errors
    ///
    /// Returns an error when the system's list cannot be written.
    fn remove(&self) -> anyhow::Result<()>;
}

impl StartupEntry for AppHandle {
    fn is_on(&self) -> anyhow::Result<bool> {
        if !self.autolaunch().is_enabled()? {
            return Ok(false);
        }
        if !cfg!(target_os = "linux") {
            return Ok(true);
        }
        // The plugin only looks whether the entry's file is there, but
        // desktops switch an entry off by a key inside it.
        let file = self
            .path()
            .home_dir()?
            .join(".config/autostart")
            .join(format!("{}.desktop", self.package_info().name));
        let entry =
            std::fs::read_to_string(&file).with_context(|| format!("read {}", file.display()))?;
        Ok(!switched_off(&entry))
    }

    fn add(&self) -> anyhow::Result<()> {
        Ok(self.autolaunch().enable()?)
    }

    fn remove(&self) -> anyhow::Result<()> {
        Ok(self.autolaunch().disable()?)
    }
}

/// Whether an XDG autostart entry says it is not to be started: hidden, or
/// switched off by GNOME's key, which other desktops write too.
fn switched_off(entry: &str) -> bool {
    entry
        .lines()
        .filter_map(|line| line.split_once('='))
        .any(|(key, value)| match (key.trim(), value.trim()) {
            ("Hidden", value) => value.eq_ignore_ascii_case("true"),
            ("X-GNOME-Autostart-enabled", value) => value.eq_ignore_ascii_case("false"),
            _ => false,
        })
}

/// Keeps the startup entry in step with what this install is.
#[derive(Debug)]
pub struct LoginStart {
    /// Where [`ADDED_FILE`] is kept.
    file: PathBuf,
}

impl LoginStart {
    /// Remembers in `files_dir` whether the entry was ever added.
    pub fn new(files_dir: &Path) -> Self {
        Self {
            file: files_dir.join(ADDED_FILE),
        }
    }

    /// Applies what this install is.
    ///
    /// A new branch gets the entry. After that the system's list decides,
    /// where both the tray and the person turn the entry on and off; one
    /// that is on is written again, since the app may have moved. Anything
    /// but a branch gets no entry, and starts over when it becomes one.
    ///
    /// # Arguments
    ///
    /// * `entry` - The system's entry for the app.
    /// * `branch` - Whether this computer is a branch.
    ///
    /// # Returns
    ///
    /// Whether the app starts at sign-in now.
    ///
    /// # Errors
    ///
    /// Returns an error when the file or the system's list cannot be read or
    /// written.
    pub fn apply(&self, entry: &impl StartupEntry, branch: bool) -> anyhow::Result<bool> {
        if !branch {
            // Whether or not the file is there: files wiped by hand take it
            // with them and leave the entry behind.
            entry.remove()?;
            self.forget()?;
            return Ok(false);
        }
        let on = !self.was_added()? || entry.is_on()?;
        if on {
            entry.add()?;
        }
        self.remember()?;
        Ok(on)
    }

    /// Turns starting at sign-in on or off, as the person asked.
    ///
    /// # Errors
    ///
    /// Returns an error when the file or the system's list cannot be written.
    pub fn set(&self, entry: &impl StartupEntry, on: bool) -> anyhow::Result<()> {
        if on {
            entry.add()?;
        } else {
            entry.remove()?;
        }
        self.remember()
    }

    /// Whether the entry was added before.
    fn was_added(&self) -> anyhow::Result<bool> {
        self.file
            .try_exists()
            .with_context(|| format!("look for {}", self.file.display()))
    }

    /// Remembers that the entry was added.
    fn remember(&self) -> anyhow::Result<()> {
        std::fs::write(&self.file, ADDED).with_context(|| format!("write {}", self.file.display()))
    }

    /// Forgets that it was.
    fn forget(&self) -> anyhow::Result<()> {
        match std::fs::remove_file(&self.file) {
            Err(err) if err.kind() != ErrorKind::NotFound => {
                Err(err).with_context(|| format!("remove {}", self.file.display()))
            }
            Ok(()) | Err(_) => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::{switched_off, LoginStart, StartupEntry};

    /// A startup list with room for this app only.
    #[derive(Default)]
    struct FakeEntry {
        /// Whether the entry is on.
        on: Cell<bool>,
        /// How often it was written.
        added: Cell<usize>,
    }

    impl StartupEntry for FakeEntry {
        fn is_on(&self) -> anyhow::Result<bool> {
            Ok(self.on.get())
        }

        fn add(&self) -> anyhow::Result<()> {
            self.on.set(true);
            self.added.set(self.added.get() + 1);
            Ok(())
        }

        fn remove(&self) -> anyhow::Result<()> {
            self.on.set(false);
            Ok(())
        }
    }

    #[test]
    fn a_new_branch_starts_at_sign_in_and_nothing_else_does() {
        let files = tempfile::tempdir().unwrap();
        let (login, entry) = (LoginStart::new(files.path()), FakeEntry::default());
        assert!(!login.apply(&entry, false).unwrap());
        assert_eq!(entry.added.get(), 0);
        assert!(login.apply(&entry, true).unwrap());
        assert!(entry.on.get());
        // The next launch points the entry at the executable again.
        assert!(login.apply(&entry, true).unwrap());
        assert_eq!(entry.added.get(), 2);
        assert!(!login.apply(&entry, false).unwrap());
        assert!(!entry.on.get());
        // Becoming a branch again starts over.
        assert!(login.apply(&entry, true).unwrap());
    }

    #[test]
    fn turned_off_stays_off_wherever_it_was_turned_off() {
        let files = tempfile::tempdir().unwrap();
        let (login, entry) = (LoginStart::new(files.path()), FakeEntry::default());
        login.apply(&entry, true).unwrap();
        // In the system's own list.
        entry.on.set(false);
        assert!(!login.apply(&entry, true).unwrap());
        assert!(!entry.on.get());
        // Turned on again there, the tray says so too.
        entry.on.set(true);
        assert!(login.apply(&entry, true).unwrap());
        entry.on.set(false);
        // In the tray.
        login.set(&entry, true).unwrap();
        assert!(login.apply(&entry, true).unwrap());
        login.set(&entry, false).unwrap();
        assert!(!login.apply(&entry, true).unwrap());
        assert!(!entry.on.get());
    }

    #[test]
    fn an_entry_left_by_wiped_files_is_removed() {
        let files = tempfile::tempdir().unwrap();
        let (login, entry) = (LoginStart::new(files.path()), FakeEntry::default());
        login.apply(&entry, true).unwrap();
        std::fs::remove_file(files.path().join(super::ADDED_FILE)).unwrap();
        assert!(!login.apply(&entry, false).unwrap());
        assert!(!entry.on.get());
    }

    #[test]
    fn a_desktop_switches_an_entry_off_inside_its_file() {
        let entry = "[Desktop Entry]\nType=Application\nName=Bookclerk";
        assert!(!switched_off(entry));
        for off in ["Hidden=true", "X-GNOME-Autostart-enabled=false"] {
            assert!(switched_off(&format!("{entry}\n{off}\n")));
        }
        for on in ["Hidden=false", "X-GNOME-Autostart-enabled = true"] {
            assert!(!switched_off(&format!("{entry}\n{on}\n")));
        }
    }
}
