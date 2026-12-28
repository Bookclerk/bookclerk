//! The secrets `bookclerk` is started with don't stay where other processes of
//! the same user can read them.

// Linux and macOS show a process's starting environment to its user.
#![cfg(any(target_os = "linux", target_os = "macos"))]
// Test code: unwrap/expect are fine here, and the probe is a C call.
#![allow(clippy::expect_used, clippy::unwrap_used, unsafe_code)]

use std::process::{Command, Stdio};

/// Stands in for the secrets.
const SECRET: &str = "canary-secret-value-0123456789abcdef";
/// The value of a variable that holds no secret, which stays readable.
const PLAIN: &str = "canary-plain-value-0123456789abcdef";

/// The environment process `pid` started with, as another process sees it.
#[cfg(target_os = "linux")]
fn environment_of(pid: u32) -> Vec<u8> {
    std::fs::read(format!("/proc/{pid}/environ")).expect("read the environment")
}

/// The arguments and environment process `pid` started with, as `ps -E`
/// reads them.
#[cfg(target_os = "macos")]
fn environment_of(pid: u32) -> Vec<u8> {
    let mut mib = [
        libc::CTL_KERN,
        libc::KERN_PROCARGS2,
        libc::pid_t::try_from(pid).expect("pid"),
    ];
    let mut buf = vec![0_u8; 1 << 20];
    let mut len = buf.len();
    // SAFETY: `mib` has three entries, and `len` is the size of `buf`.
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            buf.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    assert_eq!(rc, 0, "{}", std::io::Error::last_os_error());
    buf.truncate(len);
    buf
}

/// Whether `bytes` hold `text` anywhere.
fn holds(bytes: &[u8], text: &str) -> bool {
    bytes
        .windows(text.len())
        .any(|part| part == text.as_bytes())
}

#[test]
fn its_starting_environment_shows_no_secret() {
    let dir = tempfile::tempdir().expect("tempdir");
    let config = dir.path().join("config.toml");
    let made = Command::new("mkfifo")
        .arg(&config)
        .status()
        .expect("mkfifo");
    assert!(made.success());

    let mut child = Command::new(env!("CARGO_BIN_EXE_bookclerk"))
        .args(["library", "accounts"])
        .env("BOOKCLERK_FILES_DIR", dir.path())
        .env("BOOKCLERK_CONFIG", &config)
        .env("BOOKCLERK_TEST_PLAIN", PLAIN)
        .env("BOOKCLERK_AUTH_PASSWORD", SECRET)
        .env("BOOKCLERK_OPERATOR_TOKEN", SECRET)
        .env("BOOKCLERK_DATABASE_POSTGRES_URL", SECRET)
        .env("BOOKCLERK_OIDC_GITHUB_CLIENT_SECRET", SECRET)
        .env("BOOKCLERK_PLUGIN_S3__AWS_SECRET_ACCESS_KEY", SECRET)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start bookclerk");
    // Opens once the program opens its configuration to read it. The program
    // then waits for the text, so it is still running when we look.
    let hold = std::fs::OpenOptions::new()
        .write(true)
        .open(&config)
        .expect("open the configuration");
    let seen = environment_of(child.id());
    child.kill().expect("stop bookclerk");
    child.wait().expect("wait for bookclerk");
    drop(hold);

    assert!(holds(&seen, PLAIN), "the environment was not readable");
    assert!(!holds(&seen, SECRET), "a secret stayed readable");
}
