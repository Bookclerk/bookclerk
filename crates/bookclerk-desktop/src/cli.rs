//! The `bookclerk` command through the desktop app's own executable.
//!
//! An AppImage can put nothing on the `PATH`, and a macOS app keeps the
//! command deep in its bundle. So on both, the app's executable started with
//! [`CLI_ARG`] first becomes the command its package carries:
//! `./Bookclerk.AppImage cli version`. A Windows app has no terminal to
//! answer in; its installer puts the command on the `PATH` instead.

use std::ffi::OsString;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};

use anyhow::Context as _;

/// The first argument that asks for the command instead of the window.
const CLI_ARG: &str = "cli";

/// The command's file name.
const CLI_BIN: &str = "bookclerk";

/// Replaces this process with the packaged `bookclerk` command when the
/// arguments ask for it; otherwise returns and leaves the app to start.
///
/// # Errors
///
/// Returns an error when the arguments ask for the command and the package
/// doesn't hold it or it can't be started.
pub fn exec_if_asked() -> anyhow::Result<()> {
    let Some(args) = cli_args(std::env::args_os().skip(1)) else {
        return Ok(());
    };
    let exe = bookclerk_sandbox::current_host_exe().context("find the running app")?;
    let cli = packaged_cli(&exe)
        .with_context(|| format!("no `{CLI_BIN}` command is packaged with {}", exe.display()))?;
    let mut command = std::process::Command::new(&cli);
    command.args(args);
    if let Some(dir) = typed_in(&exe, std::env::var_os("APPDIR"), std::env::var_os("OWD")) {
        command.current_dir(dir);
    }
    Err(command.exec()).with_context(|| format!("start {}", cli.display()))
}

/// The command's own arguments, when `args` (without the program's name)
/// starts with [`CLI_ARG`].
fn cli_args(mut args: impl Iterator<Item = OsString>) -> Option<Vec<OsString>> {
    (args.next()? == CLI_ARG).then(|| args.collect())
}

/// The folder an AppImage was run in, which relative paths in the arguments
/// count from: it starts its program in a folder of its own.
///
/// # Arguments
///
/// * `exe` - The running app's executable.
/// * `mount` - `APPDIR`, where the AppImage is mounted.
/// * `ran_in` - `OWD`, where the person ran it.
///
/// # Returns
///
/// `ran_in` when `exe` comes from `mount`. Otherwise `None`: programs started
/// from another AppImage, such as a terminal, inherit its variables.
fn typed_in(exe: &Path, mount: Option<OsString>, ran_in: Option<OsString>) -> Option<PathBuf> {
    let mount = mount.filter(|mount| !mount.is_empty())?;
    let mount = bookclerk_sandbox::canonicalize(Path::new(&mount)).ok()?;
    exe.starts_with(mount)
        .then_some(ran_in)
        .flatten()
        .map(PathBuf::from)
}

/// The command beside the app's helpers, where the package installs it.
///
/// # Arguments
///
/// * `exe` - The running app's executable.
fn packaged_cli(exe: &Path) -> Option<PathBuf> {
    bookclerk_sandbox::helper_search_dirs(exe)
        .into_iter()
        .find_map(|dir| bookclerk_sandbox::require_spawn_executable(&dir.join(CLI_BIN)).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `args` as the system hands them over.
    fn os(args: &[&str]) -> std::vec::IntoIter<OsString> {
        args.iter()
            .map(OsString::from)
            .collect::<Vec<_>>()
            .into_iter()
    }

    #[test]
    fn only_a_first_argument_of_cli_asks_for_the_command() {
        assert_eq!(cli_args(os(&[])), None);
        assert_eq!(cli_args(os(&["--background"])), None);
        assert_eq!(cli_args(os(&["--background", "cli"])), None);
        assert_eq!(cli_args(os(&["cli"])), Some(vec![]));
        assert_eq!(
            cli_args(os(&["cli", "library", "list"])),
            Some(vec!["library".into(), "list".into()])
        );
    }

    #[test]
    fn only_its_own_appimage_says_where_it_was_run() {
        let dir = tempfile::tempdir().unwrap();
        let mount = dir.path().canonicalize().unwrap();
        let exe = mount.join("usr/bin/bookclerk-desktop");
        let run = |exe: &Path, mount: &Path| {
            typed_in(exe, Some(mount.into()), Some("/home/reader".into()))
        };
        assert_eq!(run(&exe, &mount), Some("/home/reader".into()));
        // An installed app, in a terminal another AppImage opened.
        assert_eq!(run(Path::new("/usr/bin/bookclerk-desktop"), &mount), None);
        assert_eq!(typed_in(&exe, None, Some("/home/reader".into())), None);
        assert_eq!(run(&exe, Path::new("")), None);
        assert_eq!(typed_in(&exe, Some(mount.into()), None), None);
    }

    #[test]
    fn the_command_is_found_in_the_packaged_runtime() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let exe = root.join("usr/bin/bookclerk-desktop");
        assert_eq!(packaged_cli(&exe), None);
        let cli = root.join("usr/lib/Bookclerk/runtime/bookclerk");
        std::fs::create_dir_all(cli.parent().unwrap()).unwrap();
        std::fs::write(&cli, b"").unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(packaged_cli(&exe), Some(cli));
    }
}
