//! What a macOS jail can reach beside its own folders: Mach services, other
//! programs' Unix sockets, and the parts of the system it may read.
//!
//! Each case re-executes this test binary, shows that the resource is reachable,
//! confines itself, and then checks that it no longer is.

#![cfg(target_os = "macos")]
// Test code: unwrap/expect are fine here, and the probes are C calls.
#![allow(clippy::expect_used, clippy::unwrap_used, unsafe_code)]

use std::ffi::CString;
use std::process::Command;

use bookclerk_sandbox::{Enforcement, NetPolicy, Policy};

/// Env var naming which helper the re-executed child should run.
const ROLE: &str = "BOOKCLERK_SEATBELT_TEST_ROLE";
/// A file outside the allowlist.
const DENIED: &str = "BOOKCLERK_SEATBELT_TEST_DENIED";

unsafe extern "C" {
    /// The port of this process's bootstrap namespace, set by libSystem.
    static bootstrap_port: libc::mach_port_t;
    /// Asks launchd for the port of a named service.
    fn bootstrap_look_up(
        bootstrap: libc::mach_port_t,
        name: *const libc::c_char,
        port: *mut libc::mach_port_t,
    ) -> libc::c_int;
}

/// Looks `service` up; `Err` carries launchd's status.
fn look_up(service: &str) -> Result<(), libc::c_int> {
    let name = CString::new(service).expect("service name");
    let mut port: libc::mach_port_t = 0;
    // SAFETY: `name` is NUL-terminated and `port` is writable, for the call.
    let status = unsafe { bootstrap_look_up(bootstrap_port, name.as_ptr(), &mut port) };
    if status == 0 {
        Ok(())
    } else {
        Err(status)
    }
}

/// Runs helper `role` in a fresh process and asserts that it succeeded.
fn run_helper(role: &str) {
    let dir = tempfile::tempdir().expect("tempdir");
    let denied = dir.path().join("master.key");
    std::fs::write(&denied, b"sealed").expect("write");
    let output = Command::new(std::env::current_exe().expect("current_exe"))
        .args(["--exact", "helper_entry_point", "--nocapture"])
        .env(ROLE, role)
        .env(
            DENIED,
            std::fs::canonicalize(&denied).expect("canonicalize"),
        )
        .output()
        .expect("run helper");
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
        "mach_offline" => child_mach(NetPolicy::Deny),
        "mach_online" => child_mach(NetPolicy::Outbound),
        "outbound" => child_outbound(),
        "watch" => child_watch(),
        "system_files" => child_system_files(),
        other => Err(format!("unknown helper role {other}")),
    };
    if let Err(err) = outcome {
        eprintln!("helper failure: {err}");
        std::process::exit(1);
    }
    std::process::exit(0);
}

/// Confines this process the way a plugin's jail is, with `net`.
fn confine(net: NetPolicy) -> Result<(), String> {
    Policy::new("test-reach")
        .net(net)
        .allow_exec(true)
        .enforcement(Enforcement::Required)
        .confine_current_process()
        .map(|_| ())
        .map_err(|err| format!("confinement failed: {err}"))
}

/// Unlisted services are refused; the listed ones still answer.
fn child_mach(net: NetPolicy) -> Result<(), String> {
    const REFUSED: [&str; 4] = [
        "com.apple.FSEvents",
        "com.apple.SecurityServer",
        "com.apple.cfprefsd.daemon",
        "com.apple.system.notification_center",
    ];
    const RESOLVER: &str = "com.apple.SystemConfiguration.DNSConfiguration";
    const USERS: &str = "com.apple.system.opendirectoryd.libinfo";
    for service in REFUSED.into_iter().chain([RESOLVER, USERS]) {
        look_up(service).map_err(|rc| format!("{service} unreachable before: {rc}"))?;
    }

    confine(net)?;

    for service in REFUSED {
        if look_up(service).is_ok() {
            return Err(format!("reached {service} from inside the jail"));
        }
    }
    look_up(USERS).map_err(|rc| format!("{USERS}: {rc}"))?;
    match (net, look_up(RESOLVER)) {
        (NetPolicy::Outbound, Err(rc)) => return Err(format!("{RESOLVER}: {rc}")),
        (NetPolicy::Deny, Ok(())) => return Err(format!("reached {RESOLVER} without network")),
        _ => {}
    }
    if net == NetPolicy::Outbound {
        use std::net::ToSocketAddrs as _;
        ("localhost", 443)
            .to_socket_addrs()
            .map_err(|err| format!("resolve localhost: {err}"))?;
    }
    Ok(())
}

#[test]
fn an_offline_jail_reaches_only_the_listed_mach_services() {
    run_helper("mach_offline");
}

#[test]
fn an_online_jail_reaches_only_the_listed_mach_services() {
    run_helper("mach_online");
}

/// Outbound network means IP and the resolver, not the user's Unix sockets.
fn child_outbound() -> Result<(), String> {
    use std::net::{TcpListener, TcpStream};
    use std::os::unix::net::{UnixListener, UnixStream};

    const RESOLVER: &str = "/var/run/mDNSResponder";
    let dir = tempfile::tempdir().map_err(|err| err.to_string())?;
    let agent = dir.path().join("agent.sock");
    let _agent = UnixListener::bind(&agent).map_err(|err| format!("bind agent: {err}"))?;
    let server = TcpListener::bind(("127.0.0.1", 0)).map_err(|err| format!("bind: {err}"))?;
    let address = server.local_addr().map_err(|err| err.to_string())?;
    UnixStream::connect(&agent).map_err(|err| format!("agent unreachable before: {err}"))?;

    confine(NetPolicy::Outbound)?;

    TcpStream::connect(address).map_err(|err| format!("tcp: {err}"))?;
    UnixStream::connect(RESOLVER).map_err(|err| format!("{RESOLVER}: {err}"))?;
    if UnixStream::connect(&agent).is_ok() {
        return Err("reached another program's socket from inside the jail".into());
    }
    Ok(())
}

#[test]
fn an_online_jail_reaches_no_other_unix_socket() {
    run_helper("outbound");
}

/// A jail that is granted file events sees changes in its folder.
fn child_watch() -> Result<(), String> {
    use notify::{RecursiveMode, Watcher as _};

    let dir = tempfile::tempdir().map_err(|err| err.to_string())?;
    let root = std::fs::canonicalize(dir.path()).map_err(|err| err.to_string())?;
    Policy::new("test-watch")
        .write(&root)
        .allow_exec(true)
        .file_events(true)
        .enforcement(Enforcement::Required)
        .confine_current_process()
        .map_err(|err| format!("confinement failed: {err}"))?;

    let (sender, events) = std::sync::mpsc::channel();
    let mut watcher =
        notify::recommended_watcher(sender).map_err(|err| format!("watcher: {err}"))?;
    watcher
        .watch(&root, RecursiveMode::Recursive)
        .map_err(|err| format!("watch: {err}"))?;
    let book = root.join("book.m4b");
    std::fs::write(&book, b"audio").map_err(|err| format!("write: {err}"))?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        let event = events
            .recv_timeout(left)
            .map_err(|err| format!("no event for the new file: {err}"))?
            .map_err(|err| format!("event: {err}"))?;
        if event.paths.contains(&book) {
            return Ok(());
        }
    }
}

#[test]
fn a_jail_with_file_events_sees_changes_in_its_folder() {
    run_helper("watch");
}

/// Program files stay readable; preferences and other configuration do not.
fn child_system_files() -> Result<(), String> {
    let denied = std::env::var(DENIED).map_err(|err| err.to_string())?;
    // The same file by the data volume's own path, below `/System`.
    let through_volume = format!("/System/Volumes/Data{denied}");
    let refused = [
        denied.as_str(),
        through_volume.as_str(),
        "/etc/bashrc",
        "/Library/Preferences/SystemConfiguration/preferences.plist",
    ];
    for path in refused {
        std::fs::read(path).map_err(|err| format!("{path} unreadable before: {err}"))?;
    }

    confine(NetPolicy::Deny)?;

    for path in refused {
        if std::fs::read(path).is_ok() {
            return Err(format!("read {path} from inside the jail"));
        }
    }
    for path in [
        "/etc/hosts",
        "/etc/ssl/cert.pem",
        "/usr/bin/true",
        "/bin/sh",
    ] {
        std::fs::read(path).map_err(|err| format!("{path}: {err}"))?;
    }
    let status = Command::new("/bin/sh")
        .args(["-c", "/usr/bin/true && echo ok >/dev/null"])
        .status()
        .map_err(|err| format!("run sh: {err}"))?;
    if !status.success() {
        return Err(format!("sh failed inside the jail: {status}"));
    }
    Ok(())
}

#[test]
fn a_jail_reads_programs_but_not_other_software_settings() {
    run_helper("system_files");
}
