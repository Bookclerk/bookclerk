//! Proof that a jailed process can't type into the terminal its host runs on.
//!
//! `TIOCSTI` queues input on a terminal as if it had been typed. Two layers
//! stop it: the host starts every jail in a session of its own
//! ([`bookclerk_sandbox::start_in_new_session`]), and the macOS profile opens
//! no terminal and allows no `ioctl` on one.
//!
//! Each case re-executes this test binary on a pseudo-terminal of its own, so
//! nothing here touches the terminal the tests run in. The helper first shows
//! that the terminal is reachable, so a refusal afterwards means something.

#![cfg(unix)]
// Test code: unwrap/expect are fine here, and the pty needs libc calls.
#![allow(clippy::expect_used, clippy::unwrap_used, unsafe_code)]

use std::os::fd::{FromRawFd as _, OwnedFd};
use std::os::unix::process::CommandExt as _;
use std::process::{Command, Output, Stdio};

/// Env var naming which helper the re-executed child should run.
const ROLE: &str = "BOOKCLERK_TERMINAL_TEST_ROLE";

/// Opens a pseudo-terminal: its master, and the path of its slave.
fn open_pty() -> (OwnedFd, std::path::PathBuf) {
    // SAFETY: plain libc pty calls; the descriptor is owned right after it is
    // opened, and `ptsname`'s static buffer is copied at once. Callers hold no
    // other pty on another thread (one lock serializes them).
    unsafe {
        let fd = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY);
        assert!(fd >= 0, "posix_openpt: {}", std::io::Error::last_os_error());
        let master = OwnedFd::from_raw_fd(fd);
        assert_eq!(libc::grantpt(fd), 0);
        assert_eq!(libc::unlockpt(fd), 0);
        let name = libc::ptsname(fd);
        assert!(!name.is_null(), "ptsname");
        let name = std::ffi::CStr::from_ptr(name).to_str().expect("utf-8");
        (master, std::path::PathBuf::from(name))
    }
}

/// Turns the terminal's echo off.
///
/// Nobody reads the master, and macOS holds an exiting process until what it
/// left on its terminal has been read, so an echoed byte would hang the helper.
fn without_echo(terminal: &std::fs::File) {
    use std::os::fd::AsRawFd as _;

    // SAFETY: `settings` is plain data that `tcgetattr` fills in before it is
    // used, and the descriptor stays open for both calls.
    unsafe {
        let mut settings: libc::termios = std::mem::zeroed();
        assert_eq!(libc::tcgetattr(terminal.as_raw_fd(), &mut settings), 0);
        settings.c_lflag &= !libc::ECHO;
        assert_eq!(
            libc::tcsetattr(terminal.as_raw_fd(), libc::TCSANOW, &settings),
            0
        );
    }
}

/// Runs helper `role` as the leader of a session on a new pseudo-terminal.
fn run_on_a_terminal(role: &str) -> Output {
    static PTY: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one_at_a_time = PTY.lock().unwrap_or_else(|err| err.into_inner());

    let (master, slave_path) = open_pty();
    let slave = {
        use std::os::unix::fs::OpenOptionsExt as _;
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOCTTY)
            .open(slave_path)
            .expect("open the pty slave")
    };
    without_echo(&slave);
    let mut command = Command::new(std::env::current_exe().expect("current_exe"));
    command
        .args(["--exact", "helper_entry_point", "--nocapture"])
        .env(ROLE, role)
        .stdin(Stdio::from(slave))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 || libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY as _, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let output = command.output().expect("run helper");
    drop(master);
    output
}

/// Asserts that the helper finished and met every expectation.
fn assert_helper(output: &Output) {
    assert!(
        output.status.success(),
        "helper failed: {}\nstdout: {}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

/// The child side. A normal test run has [`ROLE`] unset and returns at once.
#[test]
fn helper_entry_point() {
    let Ok(role) = std::env::var(ROLE) else {
        return;
    };
    let outcome = match role.as_str() {
        "new_session" => child_new_session(),
        #[cfg(target_os = "macos")]
        "seatbelt" => child_seatbelt(),
        other => Err(format!("unknown helper role {other}")),
    };
    if let Err(err) = outcome {
        eprintln!("helper failure: {err}");
        std::process::exit(1);
    }
    std::process::exit(0);
}

/// Whether `command` can open the controlling terminal it was started with.
fn child_opens_terminal(mut command: Command) -> Result<bool, String> {
    let status = command
        .args(["-c", "exec 3</dev/tty"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|err| format!("run sh: {err}"))?;
    Ok(status.success())
}

/// A plain child has the terminal; one started in a new session has none.
fn child_new_session() -> Result<(), String> {
    if !child_opens_terminal(Command::new("/bin/sh"))? {
        return Err("a plain child cannot open the terminal, so this proves nothing".into());
    }
    let mut command = Command::new("/bin/sh");
    bookclerk_sandbox::start_in_new_session(&mut command);
    if child_opens_terminal(command)? {
        return Err("a child in a new session opened the host's terminal".into());
    }
    Ok(())
}

#[test]
fn a_new_session_has_no_terminal() {
    assert_helper(&run_on_a_terminal("new_session"));
}

/// The new session is a process group too, so a group signal stops everything.
#[test]
fn a_new_session_leads_its_own_process_group() {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "sleep 30 & wait"]);
    bookclerk_sandbox::start_in_new_session(&mut command);
    let mut child = command.spawn().expect("spawn");
    let pid = libc::pid_t::try_from(child.id()).expect("pid");
    // SAFETY: plain libc calls on the pid of a child that is not reaped yet.
    let (session, group) = unsafe { (libc::getsid(pid), libc::getpgid(pid)) };
    // SAFETY: as above; the group holds only this child and its `sleep`.
    let killed = unsafe { libc::kill(-pid, libc::SIGKILL) };
    let _ = child.wait();
    assert_eq!(session, pid, "leads its session");
    assert_eq!(group, pid, "leads its process group");
    assert_eq!(killed, 0, "the group takes a signal");
}

/// Queues one byte on `terminal` as if it had been typed.
#[cfg(target_os = "macos")]
fn type_into(terminal: &std::fs::File) -> std::io::Result<()> {
    use std::os::fd::AsRawFd as _;

    let byte = b'x';
    // SAFETY: `TIOCSTI` reads one byte through the pointer, which outlives the
    // call.
    let rc = unsafe { libc::ioctl(terminal.as_raw_fd(), libc::TIOCSTI as _, &byte) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Seatbelt alone refuses the terminal, even in the terminal's own session.
#[cfg(target_os = "macos")]
fn child_seatbelt() -> Result<(), String> {
    use bookclerk_sandbox::{Enforcement, Policy};

    let open = || std::fs::File::open("/dev/tty");
    // SAFETY: `ttyname` of stdin, which is the pty; copied at once.
    let device = unsafe {
        let name = libc::ttyname(libc::STDIN_FILENO);
        if name.is_null() {
            return Err("stdin is not a terminal".into());
        }
        std::ffi::CStr::from_ptr(name)
            .to_string_lossy()
            .into_owned()
    };
    let kept = open().map_err(|err| format!("open /dev/tty before confinement: {err}"))?;
    type_into(&kept).map_err(|err| format!("TIOCSTI before confinement: {err}"))?;

    Policy::new("test-terminal")
        .allow_exec(true)
        .enforcement(Enforcement::Required)
        .confine_current_process()
        .map_err(|err| format!("confinement failed: {err}"))?;

    if type_into(&kept).is_ok() {
        return Err("typed into a terminal opened before confinement".into());
    }
    for path in ["/dev/tty", device.as_str()] {
        if std::fs::File::open(path).is_ok() {
            return Err(format!("opened {path} from inside the jail"));
        }
    }
    // The devices every program expects still work.
    for path in ["/dev/null", "/dev/zero", "/dev/random", "/dev/urandom"] {
        std::fs::File::open(path).map_err(|err| format!("open {path}: {err}"))?;
    }
    std::fs::write("/dev/null", b"x").map_err(|err| format!("write /dev/null: {err}"))?;
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn seatbelt_refuses_the_hosts_terminal() {
    assert_helper(&run_on_a_terminal("seatbelt"));
}
