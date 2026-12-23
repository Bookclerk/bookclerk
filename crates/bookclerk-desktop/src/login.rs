//! Starting with the computer: a branch's entry among the programs the
//! system starts when the person signs in.
//!
//! The app adds the entry the first time this computer is a branch and
//! removes it when it stops being one. In between the choice is the
//! person's: the tray's **Start at sign-in**, or the system's own list of
//! startup programs, turns it off, and the app never turns it back on by
//! itself. What was chosen is kept in [`CHOICE_FILE`] in the files
//! directory, so a wiped install starts over.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use tauri_plugin_autostart::AutoLaunchManager;

/// The argument the entry starts the app with: run as a branch in the
/// tray, without showing the window.
pub const BACKGROUND_ARG: &str = "--background";

/// The file in the files directory that keeps the choice.
const CHOICE_FILE: &str = "desktop.json";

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

impl StartupEntry for AutoLaunchManager {
    fn is_on(&self) -> anyhow::Result<bool> {
        Ok(self.is_enabled()?)
    }

    fn add(&self) -> anyhow::Result<()> {
        Ok(self.enable()?)
    }

    fn remove(&self) -> anyhow::Result<()> {
        Ok(self.disable()?)
    }
}

/// What [`CHOICE_FILE`] holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Choice {
    /// Whether the app starts when the person signs in to the computer.
    start_at_sign_in: bool,
}

/// Keeps the startup entry and the person's choice in step.
#[derive(Debug)]
pub struct LoginStart {
    /// Where the choice is kept.
    file: PathBuf,
}

impl LoginStart {
    /// Keeps the choice in `files_dir`.
    pub fn new(files_dir: &Path) -> Self {
        Self {
            file: files_dir.join(CHOICE_FILE),
        }
    }

    /// Applies what this install is.
    ///
    /// A branch gets the entry unless the person turned it off, here or in
    /// the system's own list; an entry still on is written again, since the
    /// app may have moved. Anything else gets no entry, and the choice is
    /// forgotten.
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
    /// Returns an error when the choice or the system's list cannot be read
    /// or written.
    pub fn apply(&self, entry: &impl StartupEntry, branch: bool) -> anyhow::Result<bool> {
        let chosen = self.read()?;
        if !branch {
            if chosen.is_some() {
                entry.remove()?;
                self.forget()?;
            }
            return Ok(false);
        }
        let on = match chosen {
            None => true,
            Some(Choice {
                start_at_sign_in: true,
            }) => entry.is_on()?,
            Some(Choice {
                start_at_sign_in: false,
            }) => return Ok(false),
        };
        if on {
            entry.add()?;
        }
        self.write(on)?;
        Ok(on)
    }

    /// Turns starting at sign-in on or off, as the person asked.
    ///
    /// # Errors
    ///
    /// Returns an error when the choice or the system's list cannot be
    /// written.
    pub fn set(&self, entry: &impl StartupEntry, on: bool) -> anyhow::Result<()> {
        if on {
            entry.add()?;
        } else {
            entry.remove()?;
        }
        self.write(on)
    }

    /// The kept choice, or `None` before the first one.
    fn read(&self) -> anyhow::Result<Option<Choice>> {
        match std::fs::read(&self.file) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .with_context(|| format!("{} is not valid", self.file.display())),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err).with_context(|| format!("read {}", self.file.display())),
        }
    }

    /// Keeps `start_at_sign_in` as the choice.
    fn write(&self, start_at_sign_in: bool) -> anyhow::Result<()> {
        let choice = Choice { start_at_sign_in };
        if self.read().ok().flatten() == Some(choice) {
            return Ok(());
        }
        std::fs::write(&self.file, serde_json::to_vec(&choice)?)
            .with_context(|| format!("write {}", self.file.display()))
    }

    /// Forgets the choice.
    fn forget(&self) -> anyhow::Result<()> {
        std::fs::remove_file(&self.file).with_context(|| format!("remove {}", self.file.display()))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::{LoginStart, StartupEntry};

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
        // In the tray.
        login.set(&entry, true).unwrap();
        assert!(login.apply(&entry, true).unwrap());
        login.set(&entry, false).unwrap();
        assert!(!login.apply(&entry, true).unwrap());
        assert!(!entry.on.get());
    }

    #[test]
    fn a_damaged_choice_changes_nothing() {
        let files = tempfile::tempdir().unwrap();
        let (login, entry) = (LoginStart::new(files.path()), FakeEntry::default());
        std::fs::write(files.path().join(super::CHOICE_FILE), "{").unwrap();
        assert!(login.apply(&entry, true).is_err());
        assert_eq!(entry.added.get(), 0);
        login.set(&entry, false).unwrap();
        assert!(!login.apply(&entry, true).unwrap());
    }
}
