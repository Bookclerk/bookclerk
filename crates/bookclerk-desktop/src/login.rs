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
use tauri::{AppHandle, Manager as _};
use tauri_plugin_autostart::ManagerExt as _;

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
        if !branch {
            // Whether or not a choice is kept: files wiped by hand take the
            // choice with them and leave the entry behind.
            entry.remove()?;
            self.forget()?;
            return Ok(false);
        }
        let on = match self.read()? {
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

    /// The kept choice, or `None` before the first one. A damaged file reads
    /// as on, which leaves the answer to the system's own list.
    fn read(&self) -> anyhow::Result<Option<Choice>> {
        match std::fs::read(&self.file) {
            Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes).unwrap_or_else(|err| {
                tracing::warn!(error = %err, file = %self.file.display(), "damaged choice");
                Choice {
                    start_at_sign_in: true,
                }
            }))),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err).with_context(|| format!("read {}", self.file.display())),
        }
    }

    /// Keeps `start_at_sign_in` as the choice.
    fn write(&self, start_at_sign_in: bool) -> anyhow::Result<()> {
        let choice = Choice { start_at_sign_in };
        std::fs::write(&self.file, serde_json::to_vec(&choice)?)
            .with_context(|| format!("write {}", self.file.display()))
    }

    /// Forgets the choice, if there is one.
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
        std::fs::remove_file(files.path().join(super::CHOICE_FILE)).unwrap();
        assert!(!login.apply(&entry, false).unwrap());
        assert!(!entry.on.get());
    }

    #[test]
    fn a_damaged_choice_leaves_it_to_the_systems_list() {
        let files = tempfile::tempdir().unwrap();
        let (login, entry) = (LoginStart::new(files.path()), FakeEntry::default());
        let damage = || std::fs::write(files.path().join(super::CHOICE_FILE), "{").unwrap();
        damage();
        assert!(!login.apply(&entry, true).unwrap());
        assert_eq!(entry.added.get(), 0);
        login.set(&entry, true).unwrap();
        damage();
        assert!(login.apply(&entry, true).unwrap());
        damage();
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
