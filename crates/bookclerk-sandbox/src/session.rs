//! Starting a child without the caller's terminal.

use std::process::Command;

/// Starts `command` in a session of its own, without a controlling terminal.
///
/// A child normally shares its parent's session, and with it the terminal the
/// parent was started from. A process in that session can queue input on the
/// terminal (`TIOCSTI`) as if it had been typed, and the shell then runs it
/// outside any jail. A session leader that opened no terminal has none to write
/// to, and nothing it starts can take one that belongs to another session.
///
/// The child also leads a new process group whose id is its pid, so signalling
/// that group reaches the child and what it started, exactly as after
/// `Command::process_group(0)`. A terminal's Ctrl+C no longer reaches it: the
/// caller has to stop it.
///
/// Does nothing on Windows, where the spawn flags decide about the console.
///
/// # Arguments
///
/// * `command` - The command to prepare. It must not also ask for a process
///   group: a group leader cannot start a session, so the spawn would fail.
#[cfg_attr(unix, allow(unsafe_code))] // `Command::pre_exec` is an unsafe fn.
pub fn start_in_new_session(command: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;

        // SAFETY: the closure runs between `fork` and `exec` and only calls
        // `setsid`, which is async-signal-safe, and reads `errno`.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    #[cfg(not(unix))]
    let _ = command;
}
