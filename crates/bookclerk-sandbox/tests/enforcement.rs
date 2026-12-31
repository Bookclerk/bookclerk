//! End-to-end proof that the jail actually holds.
//!
//! Confinement is irreversible and process-wide, so each case re-executes this
//! test binary as a child helper, confines the child, and asserts on what the
//! child could reach. A test that only inspects the [`Report`] would pass just
//! as happily against a sandbox that never engaged — which is precisely the bug
//! that shipped in the first attempt at this feature.
//!
//! Each helper exits `0` only when every expectation held, so a silently
//! unconfined child fails the test rather than passing it.

// Test code: unwrap/expect and plain casts are fine here.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::expect_used,
    clippy::unwrap_used
)]
#![cfg_attr(target_os = "linux", allow(unsafe_code))] // Raw syscalls a guest could make.

use std::path::Path;
use std::process::Command;

use bookclerk_sandbox::{Enforcement, NetPolicy, Policy};

/// Env var naming which helper the re-executed child should run.
const ROLE: &str = "BOOKCLERK_SANDBOX_TEST_ROLE";
/// Directory the child is allowed to read and write.
const ALLOWED: &str = "BOOKCLERK_SANDBOX_TEST_ALLOWED";
/// File outside the allowlist that the child must not be able to read.
const DENIED: &str = "BOOKCLERK_SANDBOX_TEST_DENIED";
/// Set on hosts that are expected to enforce, turning a skip into a failure.
const REQUIRE: &str = "BOOKCLERK_SANDBOX_REQUIRE_ENFORCEMENT";

/// Whether [`REQUIRE`] asks this host to prove it can confine.
///
/// An empty value counts as unset, so a CI matrix can clear the variable for
/// platforms where skipping is expected without depending on whether the
/// runner turns `""` into an absent variable.
fn enforcement_demanded() -> bool {
    std::env::var(REQUIRE).is_ok_and(|value| !value.trim().is_empty())
}

/// Whether this host can enforce a filesystem allowlist.
///
/// Every enforcement test is a no-op without a backend, which would let a
/// misconfigured CI runner — or a kernel that quietly lost Landlock — report
/// green while proving nothing. Setting [`REQUIRE`] makes that a failure
/// instead, so the skip is only ever taken where it is genuinely expected.
fn backend_enforces_filesystem() -> bool {
    let caps = bookclerk_sandbox::capabilities();
    assert!(
        caps.filesystem || !enforcement_demanded(),
        "{REQUIRE} is set but this host cannot enforce a filesystem \
         allowlist: {} [{}]",
        caps.detail,
        caps.backend
    );
    caps.filesystem
}

/// Run this test binary again with `ROLE` set, and return its exit status.
fn run_helper(role: &str, allowed: &Path, denied: &Path) -> std::process::Output {
    let exe = std::env::current_exe().expect("current_exe");
    let exe = exe.canonicalize().expect("canonicalize current_exe");
    assert!(exe.is_file(), "current_exe must be a regular file");
    Command::new(exe)
        .arg("--nocapture")
        // Run only the helper entry point, not the whole suite.
        .arg("helper_entry_point")
        .env(ROLE, role)
        .env(ALLOWED, allowed)
        .env(DENIED, denied)
        .output()
        .expect("spawn helper")
}

/// Confine `path` under trusted `root` (CodeQL two-state barrier).
fn under_root(path: &Path, root: &Path) -> Result<std::path::PathBuf, String> {
    bookclerk_sandbox::require_under_root(path, root).map_err(|err| err.to_string())
}

/// The child side. Dispatches on `ROLE`; a normal test run has it unset and
/// this returns immediately.
#[test]
fn helper_entry_point() {
    let Ok(role) = std::env::var(ROLE) else {
        return;
    };
    let allowed = std::path::PathBuf::from(std::env::var(ALLOWED).expect("ALLOWED"));
    let denied = std::path::PathBuf::from(std::env::var(DENIED).expect("DENIED"));

    let outcome = match role.as_str() {
        "filesystem" => child_filesystem(&allowed, &denied),
        "network_denied" => child_network_denied(&allowed),
        "network_outbound" => child_network_outbound(&allowed),
        #[cfg(unix)]
        "signals" => child_signals(&allowed),
        "media_worker_shape" => child_media_worker_shape(&allowed, &denied),
        "plugin_guest_shape" => child_plugin_guest_shape(&allowed),
        #[cfg(target_os = "macos")]
        "guest_pathname_ipc" => child_guest_pathname_ipc(&allowed, &denied),
        #[cfg(target_os = "linux")]
        "linux_guest_sockets" => linux::child_guest_sockets(&allowed, &denied),
        #[cfg(target_os = "linux")]
        "linux_front_door_sockets" => linux::child_front_door_sockets(&allowed, &denied),
        #[cfg(target_os = "linux")]
        "linux_filter_bypasses" => linux::child_filter_bypasses(&allowed),
        #[cfg(target_os = "linux")]
        "linux_gpu_grant" => linux::child_gpu_grant(&allowed),
        other => Err(format!("unknown helper role {other}")),
    };

    match outcome {
        Ok(()) => std::process::exit(0),
        Err(err) => {
            eprintln!("helper failure: {err}");
            std::process::exit(1);
        }
    }
}

/// Confine to `allowed`, then verify the allowlist is real in both directions.
fn child_filesystem(allowed: &Path, denied: &Path) -> Result<(), String> {
    let allowed = under_root(allowed, allowed)?;
    let denied_root = denied.parent().unwrap_or(denied);
    let denied = under_root(denied, denied_root)?;

    // Prove the denied path is readable *before* confinement, so a failure after
    // it cannot be blamed on a bad path or missing fixture.
    std::fs::read_to_string(&denied)
        .map_err(|err| format!("denied path unreadable before confinement: {err}"))?;

    let report = Policy::new("test-filesystem")
        .write(&allowed)
        .enforcement(Enforcement::Required)
        .confine_current_process()
        .map_err(|err| format!("confinement failed: {err}"))?;

    if !report.is_confined() {
        return Err(format!("report says unconfined: {}", report.summary()));
    }

    if std::fs::read_to_string(&denied).is_ok() {
        return Err(format!(
            "read the denied path at {} from inside the jail",
            denied.display()
        ));
    }

    // The allowlist must still work, or the jail is useless rather than secure.
    let scratch = under_root(&allowed.join("written-inside-jail.txt"), &allowed)?;
    std::fs::write(&scratch, b"ok").map_err(|err| format!("write inside allowlist: {err}"))?;
    std::fs::read_to_string(&scratch).map_err(|err| format!("read inside allowlist: {err}"))?;

    // Creating a *sibling* of the allowed dir must fail; otherwise the rule was
    // applied to the parent rather than the directory itself.
    // Intentional traversal probe — do not wrap with under_root (it would refuse).
    let escape = allowed.join("..").join("escaped.txt");
    if std::fs::write(&escape, b"nope").is_ok() {
        return Err("wrote outside the allowlist via a parent traversal".to_string());
    }

    // Discarding output has to keep working. A read-only `/dev/null` breaks
    // ordinary shell redirects and any library that silences itself that way.
    std::fs::write("/dev/null", b"discard")
        .map_err(|err| format!("/dev/null is not writable inside the jail: {err}"))?;

    Ok(())
}

/// `NetPolicy::Deny` must refuse IP sockets outright.
fn child_network_denied(allowed: &Path) -> Result<(), String> {
    Policy::new("test-network")
        .write(allowed)
        .net(NetPolicy::Deny)
        .enforcement(Enforcement::Required)
        .confine_current_process()
        .map_err(|err| format!("confinement failed: {err}"))?;

    // Any IP socket at all, not just a successful connection.
    match std::net::TcpStream::connect("127.0.0.1:9") {
        Ok(_) => Err("opened a TCP connection under NetPolicy::Deny".to_string()),
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => Ok(()),
        // A refused connection means the socket was created, so the filter did
        // not engage. Connection-refused is a failure here, not a pass.
        Err(err) => Err(format!(
            "expected PermissionDenied from socket(2), got {:?}: {err}",
            err.kind()
        )),
    }
}

/// `NetPolicy::Outbound` must still allow sockets but refuse every listener.
fn child_network_outbound(allowed: &Path) -> Result<(), String> {
    Policy::new("test-network-outbound")
        .write(allowed)
        .net(NetPolicy::Outbound)
        .enforcement(Enforcement::Required)
        .confine_current_process()
        .map_err(|err| format!("confinement failed: {err}"))?;

    // Sockets themselves must still work, or a plugin could not fetch anything.
    // Port 9 (discard) is closed here, so a refusal proves socket(2) succeeded.
    match std::net::TcpStream::connect("127.0.0.1:9") {
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            return Err("outbound connections were blocked under Outbound".to_string())
        }
        _ => {}
    }

    if std::net::TcpListener::bind("127.0.0.1:0").is_ok() {
        return Err("bound a listener under NetPolicy::Outbound".to_string());
    }
    Ok(())
}

/// A confined launcher must be able to stop what it started: a jailed
/// `bookclerk-workerd` kills its workerd when the host is gone, and nothing
/// outside the jail is left to do it.
#[cfg(unix)]
fn child_signals(allowed: &Path) -> Result<(), String> {
    Policy::new("test-signals")
        .write(allowed)
        .allow_exec(true)
        .enforcement(Enforcement::Required)
        .confine_current_process()
        .map_err(|err| format!("confinement failed: {err}"))?;

    let mut child = std::process::Command::new("/bin/sleep")
        .arg("30")
        .spawn()
        .map_err(|err| format!("start a child: {err}"))?;
    child
        .kill()
        .map_err(|err| format!("could not kill its own child: {err}"))?;
    child
        .wait()
        .map_err(|err| format!("wait for the killed child: {err}"))?;

    // Seatbelt always scopes signals. Landlock does from ABI 6 on, so an older
    // kernel would fail this without anything being wrong with the policy.
    #[cfg(target_os = "macos")]
    {
        let outside = std::os::unix::process::parent_id().to_string();
        let probe = std::process::Command::new("/bin/kill")
            .args(["-0", &outside])
            .output()
            .map_err(|err| format!("run kill: {err}"))?;
        if probe.status.success() {
            return Err("signalled a process outside the jail".to_string());
        }
    }
    Ok(())
}

/// Mirrors the policy `bookclerk-media-worker` builds: read the job's input
/// file, write the job's output directory, no network.
///
/// The worker derives its allowlist from the job, so this is the shape that
/// actually has to hold in production — a media job must not be able to reach
/// `master.key` or `library.db` even though they sit under the same files dir.
fn child_media_worker_shape(job_dir: &Path, files_dir: &Path) -> Result<(), String> {
    let job_dir = under_root(job_dir, job_dir)?;
    let files_dir = under_root(files_dir, files_dir)?;
    let input = under_root(&job_dir.join("book.m4b"), &job_dir)?;
    let output_dir = under_root(&job_dir.join("out"), &job_dir)?;
    std::fs::create_dir_all(&output_dir).map_err(|err| format!("create output dir: {err}"))?;

    let master_key = under_root(&files_dir.join("master.key"), &files_dir)?;
    let library_db = under_root(&files_dir.join("library.db"), &files_dir)?;

    Policy::new("media-worker:encode_mp3")
        .read(&input)
        .write(&output_dir)
        .net(NetPolicy::Deny)
        .allow_exec(false)
        .enforcement(Enforcement::Required)
        .confine_current_process()
        .map_err(|err| format!("confinement failed: {err}"))?;

    for denied in [&master_key, &library_db] {
        if std::fs::read(denied).is_ok() {
            return Err(format!("media job read {}", denied.display()));
        }
    }

    // The job's own paths must still work.
    std::fs::read(&input).map_err(|err| format!("declared input unreadable: {err}"))?;
    let encoded = under_root(&output_dir.join("encoded.mp3"), &output_dir)?;
    std::fs::write(&encoded, b"out")
        .map_err(|err| format!("declared output dir unwritable: {err}"))?;

    // Writing into the files dir must fail even though a sibling is writable.
    let planted = under_root(&files_dir.join("planted"), &files_dir)?;
    if std::fs::write(&planted, b"x").is_ok() {
        return Err("media job wrote into the files dir".to_string());
    }

    // Codecs start threads, but nothing that could outlive the worker.
    std::thread::Builder::new()
        .spawn(|| ())
        .map_err(|err| format!("a thread could not start: {err}"))?
        .join()
        .map_err(|_| "the thread panicked".to_string())?;
    #[cfg(unix)]
    no_new_process()?;
    Ok(())
}

/// Tries every way to start a process; each must be refused.
#[cfg(unix)]
#[allow(unsafe_code)] // Raw `fork` and `clone` have no safe wrapper.
fn no_new_process() -> Result<(), String> {
    let refused = |how: &str, pid: i64| match pid {
        // SAFETY: ends the child at once, running nothing of this process.
        0 => unsafe { libc::_exit(0) },
        ..=-1 => Ok(()),
        _ => Err(format!("{how} started a process")),
    };
    // SAFETY: a child, if there is one, only calls `_exit`.
    refused("fork", i64::from(unsafe { libc::fork() }))?;
    #[cfg(target_os = "linux")]
    {
        // SAFETY: as above; no flag shares memory with the child.
        let pid = unsafe { libc::syscall(libc::SYS_clone, libc::SIGCHLD, 0, 0, 0, 0) };
        refused("clone", pid)?;
        // `struct clone_args`: only the exit signal, the fifth field, is set.
        let args: [u64; 8] = [0, 0, 0, 0, libc::SIGCHLD as u64, 0, 0, 0];
        // SAFETY: `args` outlives the call and its size is passed.
        let pid = unsafe {
            libc::syscall(
                libc::SYS_clone3,
                args.as_ptr(),
                std::mem::size_of_val(&args),
            )
        };
        refused("clone3", pid)?;
    }
    Ok(())
}

/// Mirrors nested Landlock/Seatbelt rules: a read-only parent with more
/// specific writable children. Product plugin state is a sibling
/// (`$FILES_DIR/plugin-state/<PluginKey fs-id>/{data,tmp}`), not nested under
/// the install tree; this probe still uses nested `plugins/probe/{data,tmp}`
/// to prove the backend honours the more specific write grant.
fn child_plugin_guest_shape(files_dir: &Path) -> Result<(), String> {
    let files_dir = under_root(files_dir, files_dir)?;
    let install = under_root(&files_dir.join("plugins").join("probe"), &files_dir)?;
    let data = under_root(&install.join("data"), &files_dir)?;
    let scratch = under_root(&install.join("tmp"), &files_dir)?;
    let cache = under_root(&files_dir.join("cache"), &files_dir)?;
    for dir in [&data, &scratch, &cache] {
        std::fs::create_dir_all(dir).map_err(|err| format!("create {}: {err}", dir.display()))?;
    }

    Policy::new("plugin:probe")
        .read(&install)
        .write(&data)
        .write(&scratch)
        .write(&cache)
        .net(NetPolicy::Outbound)
        // The launcher execs the guest, so a plugin jail always permits this.
        .allow_exec(true)
        .enforcement(Enforcement::Required)
        .confine_current_process()
        .map_err(|err| format!("confinement failed: {err}"))?;

    for denied in [
        under_root(&files_dir.join("master.key"), &files_dir)?,
        under_root(&files_dir.join("library.db"), &files_dir)?,
    ] {
        if std::fs::read(&denied).is_ok() {
            return Err(format!("guest read {}", denied.display()));
        }
    }

    // A guest reads its own manifest and binary, and must not be able to rewrite
    // either — the next start would read them back.
    let manifest = under_root(&install.join("plugin.toml"), &files_dir)?;
    std::fs::read(&manifest).map_err(|err| format!("own manifest unreadable: {err}"))?;
    if std::fs::write(&manifest, b"id = \"other\"").is_ok() {
        return Err("guest rewrote its own manifest".to_string());
    }

    for writable in [
        under_root(&data.join("state"), &files_dir)?,
        under_root(&scratch.join("job"), &files_dir)?,
        under_root(&cache.join("part"), &files_dir)?,
    ] {
        std::fs::write(&writable, b"ok")
            .map_err(|err| format!("{} unwritable: {err}", writable.display()))?;
    }

    let planted = under_root(&files_dir.join("planted"), &files_dir)?;
    if std::fs::write(&planted, b"x").is_ok() {
        return Err("guest wrote into the files dir".to_string());
    }
    Ok(())
}

#[test]
fn media_worker_policy_shape_cannot_reach_key_material() {
    if !backend_enforces_filesystem() {
        eprintln!("skipping: no filesystem confinement on this host");
        return;
    }

    let job_dir = tempfile::tempdir().expect("tempdir");
    let files_dir = tempfile::tempdir().expect("tempdir");
    let book =
        bookclerk_sandbox::require_under_root(&job_dir.path().join("book.m4b"), job_dir.path())
            .expect("book under job_dir");
    let key = bookclerk_sandbox::require_under_root(
        &files_dir.path().join("master.key"),
        files_dir.path(),
    )
    .expect("key under files_dir");
    let db = bookclerk_sandbox::require_under_root(
        &files_dir.path().join("library.db"),
        files_dir.path(),
    )
    .expect("db under files_dir");
    std::fs::write(&book, b"fake audio").expect("write input");
    std::fs::write(&key, b"sealed-dek").expect("write key");
    std::fs::write(&db, b"sqlite").expect("write db");

    let output = run_helper("media_worker_shape", job_dir.path(), files_dir.path());
    assert!(
        output.status.success(),
        "helper failed\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

#[test]
fn plugin_guest_policy_shape_writes_only_its_own_directories() {
    if !backend_enforces_filesystem() {
        eprintln!("skipping: no filesystem confinement on this host");
        return;
    }

    let files_dir = tempfile::tempdir().expect("tempdir");
    let install = files_dir.path().join("plugins").join("probe");
    std::fs::create_dir_all(&install).expect("create install dir");
    std::fs::write(install.join("plugin.toml"), b"id = \"probe\"\n").expect("write manifest");
    std::fs::write(files_dir.path().join("master.key"), b"sealed-dek").expect("write key");
    std::fs::write(files_dir.path().join("library.db"), b"sqlite").expect("write db");

    let output = run_helper(
        "plugin_guest_shape",
        files_dir.path(),
        &files_dir.path().join("master.key"),
    );
    assert!(
        output.status.success(),
        "helper failed\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

#[test]
fn filesystem_allowlist_blocks_paths_outside_it() {
    if !backend_enforces_filesystem() {
        eprintln!("skipping: no filesystem confinement on this host");
        return;
    }

    let jail = tempfile::tempdir().expect("tempdir");
    let vault = tempfile::tempdir().expect("tempdir");
    let denied = vault.path().join("master.key");
    std::fs::write(
        &denied,
        [b"pretend-this-is-a-".as_slice(), b"data-encryption-key"].concat(),
    )
    .expect("write denied fixture");

    let output = run_helper("filesystem", jail.path(), &denied);
    assert!(
        output.status.success(),
        "helper failed\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

/// A rule names the directory it was asked for, whatever its name holds, and
/// not the one whose name is left when punctuation is dropped.
#[test]
fn a_directory_with_punctuation_in_its_name_is_the_one_allowed() {
    if !backend_enforces_filesystem() {
        eprintln!("skipping: no filesystem confinement on this host");
        return;
    }

    let root = tempfile::tempdir().expect("tempdir");
    let allowed = root.path().join("Books (new); old");
    let lookalike = root.path().join("Books new old");
    for dir in [&allowed, &lookalike] {
        std::fs::create_dir(dir).expect("create dir");
    }
    let denied = lookalike.join("master.key");
    std::fs::write(&denied, b"sealed-dek").expect("write denied file");

    let output = run_helper("filesystem", &allowed, &denied);
    assert!(
        output.status.success(),
        "helper failed\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

#[test]
fn network_denied_policy_blocks_ip_sockets() {
    if !backend_enforces_filesystem() {
        eprintln!("skipping: no confinement on this host");
        return;
    }

    let jail = tempfile::tempdir().expect("tempdir");
    let unused = jail.path().join("unused");
    std::fs::write(&unused, b"x").expect("write");

    let output = run_helper("network_denied", jail.path(), &unused);
    assert!(
        output.status.success(),
        "helper failed\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

#[test]
fn outbound_policy_allows_sockets_but_refuses_listeners() {
    if !backend_enforces_filesystem() {
        eprintln!("skipping: no confinement on this host");
        return;
    }

    let jail = tempfile::tempdir().expect("tempdir");
    let output = run_helper("network_outbound", jail.path(), &jail.path().join("unused"));
    assert!(
        output.status.success(),
        "helper failed\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

#[test]
#[cfg(unix)]
fn a_confined_process_can_kill_its_own_child() {
    if !backend_enforces_filesystem() {
        eprintln!("skipping: no confinement on this host");
        return;
    }

    let jail = tempfile::tempdir().expect("tempdir");
    let output = run_helper("signals", jail.path(), &jail.path().join("unused"));
    assert!(
        output.status.success(),
        "helper failed\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

#[test]
fn required_enforcement_fails_when_backend_is_missing() {
    // On a host with no backend, `Required` must surface an error rather than
    // running unconfined. Where a backend exists this asserts the happy path.
    let jail = tempfile::tempdir().expect("tempdir");
    let policy = Policy::new("probe")
        // Without the system set the only writable entry is the declared one,
        // which keeps this about path resolution rather than about `/dev/null`.
        .system_paths(false)
        .write(jail.path())
        .enforcement(Enforcement::Required);

    if backend_enforces_filesystem() {
        // Confinement is irreversible, so only check that the policy resolves.
        // Compared by physical location rather than by spelling: resolution is
        // what makes the rule match on macOS, where the temp dir is reached
        // through a symlink, and Windows entries drop a `\\?\` prefix.
        let resolved = policy.resolved_writes();
        assert_eq!(resolved.len(), 1, "expected one entry, got {resolved:?}");
        assert_eq!(
            std::fs::canonicalize(&resolved[0]).expect("canonicalize entry"),
            std::fs::canonicalize(jail.path()).expect("canonicalize jail"),
        );
    } else {
        let err = policy
            .confine_current_process()
            .expect_err("Required must fail without a backend");
        assert!(err.to_string().contains("not enforced"), "got: {err}");
    }
}

/// Required Seatbelt: the guest may use one private IPC directory and nothing else.
///
/// TCP smoke is a different policy. This case binds and connects pathname
/// sockets inside the directory, then proves bind and connect outside it fail.
/// A missing Seatbelt is a skip only when enforcement is not demanded.
#[cfg(target_os = "macos")]
#[test]
fn required_seatbelt_allows_only_the_guest_ipc_directory() {
    if !backend_enforces_filesystem() {
        eprintln!("skipping: no filesystem confinement on this host");
        return;
    }

    let ipc = bookclerk_sandbox::create_guest_ipc_dir().expect("guest ipc dir");
    let outside = std::path::PathBuf::from(format!(
        "/tmp/bc-out-{:08x}",
        std::process::id().wrapping_mul(0x9E37)
    ));
    let _cleanup_ipc = RemoveDir(&ipc);
    let _cleanup_outside = RemoveDir(&outside);
    std::fs::create_dir_all(&outside).expect("outside dir");
    let listener = std::os::unix::net::UnixListener::bind(outside.join("outside.sock"))
        .expect("outside listener");

    let output = run_helper("guest_pathname_ipc", Path::new(&ipc), &outside);
    drop(listener);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success()
        && stderr.contains("Seatbelt cannot be applied")
        && !enforcement_demanded()
    {
        eprintln!("skipping: Seatbelt cannot be applied\n{stderr}");
        return;
    }
    assert!(
        output.status.success(),
        "helper failed\nstdout: {}\nstderr: {stderr}",
        String::from_utf8_lossy(&output.stdout),
    );
}

/// Removes a directory when the test returns, including on assertion failure.
#[cfg(target_os = "macos")]
struct RemoveDir<'a>(&'a Path);

#[cfg(target_os = "macos")]
impl Drop for RemoveDir<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.0);
    }
}

/// Bind and connect inside `ipc`; refuse both against `outside`.
#[cfg(target_os = "macos")]
fn child_guest_pathname_ipc(ipc: &Path, outside: &Path) -> Result<(), String> {
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::time::Duration;

    let report = Policy::new("guest-ipc")
        .write(ipc)
        .unix_socket_dirs(Some(vec![ipc.to_path_buf()]))
        .net(NetPolicy::Deny)
        .enforcement(Enforcement::Required)
        .system_paths(true)
        .confine_current_process()
        .map_err(|err| {
            let msg = err.to_string();
            if msg.contains("sandbox_init") || msg.contains("seatbelt") {
                format!("Seatbelt cannot be applied: {msg}")
            } else {
                format!("confinement failed: {msg}")
            }
        })?;
    if !report.is_confined() {
        return Err(format!(
            "Seatbelt cannot be applied: report says unconfined: {}",
            report.summary()
        ));
    }

    exchange_unix(
        &ipc.join("cb.sock"),
        b"oauth",
        b"code",
        Duration::from_secs(2),
    )?;
    exchange_unix(
        &ipc.join(".s.PGSQL.5432"),
        b"SELECT 1",
        b"1",
        Duration::from_secs(2),
    )?;

    if UnixListener::bind(outside.join("nope.sock")).is_ok() {
        return Err("bound a pathname socket outside the guest IPC directory".into());
    }
    if UnixStream::connect(outside.join("outside.sock")).is_ok() {
        return Err("connected to a pathname socket outside the guest IPC directory".into());
    }
    Ok(())
}

/// Bind `path`, exchange `request` for `response` on one connection.
#[cfg(target_os = "macos")]
fn exchange_unix(
    path: &Path,
    request: &[u8],
    response: &[u8],
    timeout: std::time::Duration,
) -> Result<(), String> {
    use std::io::{Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};

    let listener =
        UnixListener::bind(path).map_err(|err| format!("bind {}: {err}", path.display()))?;
    let (tx, rx) = std::sync::mpsc::channel();
    let expected = request.to_vec();
    let reply = response.to_vec();
    std::thread::spawn(move || {
        let result = (|| {
            let (mut stream, _) = listener.accept().map_err(|err| format!("accept: {err}"))?;
            stream
                .set_read_timeout(Some(timeout))
                .map_err(|err| format!("server read timeout: {err}"))?;
            let mut buf = vec![0_u8; expected.len()];
            stream
                .read_exact(&mut buf)
                .map_err(|err| format!("server read: {err}"))?;
            if buf != expected {
                return Err(format!("expected {expected:?}, got {buf:?}"));
            }
            stream
                .write_all(&reply)
                .map_err(|err| format!("server write: {err}"))?;
            Ok(())
        })();
        let _ = tx.send(result);
    });
    let mut client =
        UnixStream::connect(path).map_err(|err| format!("connect {}: {err}", path.display()))?;
    client
        .set_read_timeout(Some(timeout))
        .map_err(|err| format!("client read timeout: {err}"))?;
    client
        .write_all(request)
        .map_err(|err| format!("client write {}: {err}", path.display()))?;
    let mut buf = vec![0_u8; response.len()];
    client
        .read_exact(&mut buf)
        .map_err(|err| format!("client read {}: {err}", path.display()))?;
    if buf != response {
        return Err(format!(
            "{} exchange got {buf:?}, expected {response:?}",
            path.display()
        ));
    }
    rx.recv_timeout(timeout)
        .map_err(|_| format!("{} accept timed out", path.display()))?
}

/// Cases for the Landlock and seccomp backend: what a native guest and a
/// workerd front door can reach through a socket.
#[cfg(target_os = "linux")]
mod linux {
    use std::io::{Error, ErrorKind};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::net::{UnixDatagram, UnixListener, UnixStream};
    use std::path::Path;

    use bookclerk_sandbox::{Enforcement, GpuAccess, LayerStatus, NetPolicy, Policy};

    use super::{backend_enforces_filesystem, run_helper};

    /// Stream socket the test listens on outside the jail, like a session bus.
    const HOST_STREAM: &str = "bus.sock";
    /// Datagram socket the test listens on outside the jail, like a journal.
    const HOST_DATAGRAM: &str = "journal.sock";

    /// Highest address family number any kernel has had, with room to spare.
    const FAMILIES: std::ops::Range<libc::c_int> = 0..64;

    /// Turns a syscall's return value into a result.
    fn check(rc: libc::c_long) -> Result<libc::c_long, Error> {
        if rc < 0 {
            Err(Error::last_os_error())
        } else {
            Ok(rc)
        }
    }

    /// `socket(2)`, closing the descriptor again.
    fn open_socket(family: libc::c_int, kind: libc::c_int) -> Result<OwnedFd, Error> {
        // SAFETY: no pointers; a non-negative result is a descriptor we own.
        unsafe {
            let fd = check(libc::c_long::from(libc::socket(family, kind, 0)))?;
            Ok(OwnedFd::from_raw_fd(fd as i32))
        }
    }

    /// Fails unless `result` is the refusal a seccomp filter gives.
    fn expect_eperm<T>(what: &str, result: Result<T, Error>) -> Result<(), String> {
        match result {
            Ok(_) => Err(format!("{what} succeeded inside the jail")),
            Err(err) if err.raw_os_error() == Some(libc::EPERM) => Ok(()),
            // Any other error came from the kernel's own code, past the filter.
            Err(err) => Err(format!("{what} got past the filter: {err}")),
        }
    }

    /// The native guest's jail: no network, and no socket directory.
    fn guest(allowed: &Path) -> Policy {
        Policy::new("plugin:probe:guest")
            .write(allowed)
            .net(NetPolicy::Deny)
            .unix_socket_dirs(Some(Vec::new()))
            .allow_exec(true)
            .enforcement(Enforcement::Required)
    }

    /// A guest that could connect to the session bus could ask it to start a
    /// program with no jail at all.
    pub(super) fn child_guest_sockets(allowed: &Path, outside: &Path) -> Result<(), String> {
        let stream = outside.join(HOST_STREAM);
        let datagram = outside.join(HOST_DATAGRAM);
        // Both must work before, so a refusal after is the jail's.
        UnixStream::connect(&stream).map_err(|err| format!("reach the bus unjailed: {err}"))?;
        UnixDatagram::unbound()
            .and_then(|socket| socket.send_to(b"before", &datagram))
            .map_err(|err| format!("reach the journal unjailed: {err}"))?;

        guest(allowed)
            .confine_current_process()
            .map_err(|err| format!("confinement failed: {err}"))?;

        expect_eperm("connecting to a host socket", UnixStream::connect(&stream))?;
        expect_eperm("a datagram pair", UnixDatagram::pair())?;
        for family in FAMILIES {
            for kind in [libc::SOCK_STREAM, libc::SOCK_DGRAM, libc::SOCK_RAW] {
                expect_eperm(
                    &format!("socket({family}, {kind})"),
                    open_socket(family, kind),
                )?;
            }
        }

        // What runtimes need of sockets still has to work.
        UnixStream::pair().map_err(|err| format!("a stream pair: {err}"))?;
        Ok(())
    }

    /// The front door needs a Unix socket of its own and nothing of the host's.
    pub(super) fn child_front_door_sockets(allowed: &Path, outside: &Path) -> Result<(), String> {
        let report = Policy::new("plugin:probe:gateway")
            .write(allowed)
            .net(NetPolicy::LocalIpc)
            .allow_exec(true)
            .enforcement(Enforcement::Required)
            .confine_current_process()
            .map_err(|err| format!("confinement failed: {err}"))?;

        let own = allowed.join("bridge.sock");
        let listener = UnixListener::bind(&own).map_err(|err| format!("bind its own: {err}"))?;
        UnixStream::connect(&own).map_err(|err| format!("connect to its own: {err}"))?;
        listener.accept().map_err(|err| format!("accept: {err}"))?;

        expect_eperm("a datagram socket", UnixDatagram::unbound())?;
        for family in FAMILIES.filter(|family| *family != libc::AF_UNIX) {
            expect_eperm(
                &format!("socket({family})"),
                open_socket(family, libc::SOCK_STREAM),
            )?;
        }

        // Only a new enough Landlock keeps it from the host's sockets, and the
        // report has to say which of the two this is.
        let reached = UnixStream::connect(outside.join(HOST_STREAM));
        match (&report.network, reached) {
            (LayerStatus::Enforced, Err(err)) if err.kind() == ErrorKind::PermissionDenied => {
                Ok(())
            }
            (LayerStatus::Partial(_), Ok(_)) => Ok(()),
            (status, outcome) => Err(format!(
                "report says network={status}, but a host socket gave {outcome:?}"
            )),
        }
    }

    /// Ways to make a socket, or any refused call, that skip `socket(2)`.
    pub(super) fn child_filter_bypasses(allowed: &Path) -> Result<(), String> {
        let inherited = open_socket(libc::AF_INET, libc::SOCK_STREAM)
            .map_err(|err| format!("open a socket unjailed: {err}"))?;
        guest(allowed)
            .confine_current_process()
            .map_err(|err| format!("confinement failed: {err}"))?;

        // A ring runs `socket` and `connect` where no filter sees them.
        for (name, nr) in [
            ("io_uring_setup", libc::SYS_io_uring_setup),
            ("io_uring_enter", libc::SYS_io_uring_enter),
            ("io_uring_register", libc::SYS_io_uring_register),
        ] {
            // SAFETY: null arguments; at worst the kernel reports a fault.
            expect_eperm(name, check(unsafe { libc::syscall(nr, 0, 0, 0, 0, 0, 0) }))?;
        }

        // On x86-64 the same calls exist under a second set of numbers. A
        // kernel without that table answers `ENOSYS`, so `EPERM` is the filter.
        #[cfg(target_arch = "x86_64")]
        for nr in [libc::SYS_socket, libc::SYS_execve, libc::SYS_getpid] {
            const X32_SYSCALL_BIT: libc::c_long = 0x4000_0000;
            // SAFETY: null arguments; at worst the kernel reports a fault.
            let answer = check(unsafe { libc::syscall(X32_SYSCALL_BIT | nr, 0, 0, 0) });
            expect_eperm(&format!("x32 syscall {nr}"), answer)?;
        }

        // New namespaces would bring back what the filter's `unshare` rule
        // takes away. `clone3` must look missing, or C libraries give up
        // instead of falling back to `clone`.
        // SAFETY: with these arguments a successful `clone` acts like `fork`,
        // and the child leaves at once.
        let cloned = unsafe {
            let flags = libc::c_long::from(libc::CLONE_NEWUSER | libc::SIGCHLD);
            let pid = libc::syscall(libc::SYS_clone, flags, 0, 0, 0, 0);
            if pid == 0 {
                libc::_exit(0);
            }
            pid
        };
        expect_eperm("clone(CLONE_NEWUSER)", check(cloned))?;
        // SAFETY: a null argument struct of size zero is refused by any kernel.
        let clone3 = check(unsafe { libc::syscall(libc::SYS_clone3, 0, 0) });
        match clone3 {
            Err(err) if err.raw_os_error() == Some(libc::ENOSYS) => {}
            other => return Err(format!("clone3 gave {other:?}, expected ENOSYS")),
        }
        std::thread::spawn(|| ())
            .join()
            .map_err(|_| "a thread panicked".to_string())?;
        std::process::Command::new("/bin/true")
            .status()
            .map_err(|err| format!("start a child: {err}"))?;

        // A TCP socket from before the jail must not connect either. Port 9 is
        // closed, so a refusal by the peer means the kernel tried.
        let addr = libc::sockaddr_in {
            sin_family: libc::AF_INET as libc::sa_family_t,
            sin_port: 9_u16.to_be(),
            sin_addr: libc::in_addr {
                s_addr: u32::from(std::net::Ipv4Addr::LOCALHOST).to_be(),
            },
            sin_zero: [0; 8],
        };
        // SAFETY: `addr` outlives the call and its size is passed with it.
        let connected = check(libc::c_long::from(unsafe {
            libc::connect(
                inherited.as_raw_fd(),
                std::ptr::from_ref(&addr).cast(),
                size_of_val(&addr) as libc::socklen_t,
            )
        }));
        // SAFETY: asks for the Landlock version; no memory is passed.
        let abi = unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, 0, 0, 1) };
        match connected {
            Err(err) if err.raw_os_error() == Some(libc::EACCES) => Ok(()),
            // TCP rules came with ABI 4.
            _ if abi < 4 => Ok(()),
            other => Err(format!("an inherited TCP socket connected: {other:?}")),
        }
    }

    /// An abstract Unix address: a NUL byte, then `name`.
    fn abstract_address(name: &[u8]) -> (libc::sockaddr_un, libc::socklen_t) {
        // SAFETY: all-zero bytes are a valid `sockaddr_un`.
        let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        address.sun_family = libc::AF_UNIX as libc::sa_family_t;
        for (slot, byte) in address.sun_path[1..].iter_mut().zip(name) {
            *slot = *byte as libc::c_char;
        }
        let length = std::mem::size_of::<libc::sa_family_t>() + 1 + name.len();
        (address, length as libc::socklen_t)
    }

    /// The errno of `ioctl(TCGETS)` on `file`, which no device here answers.
    fn terminal_ioctl_error(file: &std::fs::File) -> Option<i32> {
        // SAFETY: `termios` is plain data the kernel fills in or leaves alone.
        let rc = unsafe {
            let mut termios: libc::termios = std::mem::zeroed();
            libc::ioctl(file.as_raw_fd(), libc::TCGETS, &mut termios)
        };
        check(libc::c_long::from(rc))
            .err()
            .and_then(|err| err.raw_os_error())
    }

    /// A guest with a graphics card grant: the device file it was given and
    /// the one socket a driver needs, and nothing that makes either a way
    /// out. `/dev/zero` stands in for the card, as a device the system set
    /// leaves read-only.
    pub(super) fn child_gpu_grant(allowed: &Path) -> Result<(), String> {
        let policy = guest(allowed).gpu(Some(GpuAccess {
            devices: vec!["/dev/zero".into()],
            listen_socket: true,
        }));
        // Landlock withholds `ioctl` on a device from its fifth version on
        // (Linux 6.10). Asked before confinement, which may refuse the call.
        // SAFETY: a null attribute and size 0 with the version flag (1)
        // only reads the kernel's Landlock version.
        let landlock_version = unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                std::ptr::null::<libc::c_void>(),
                0usize,
                1u32,
            )
        };
        let withholds_ioctl = landlock_version >= 5;
        let report = policy
            .confine_current_process()
            .map_err(|err| format!("confinement failed: {err}"))?;
        if !matches!(report.syscall, LayerStatus::Enforced) {
            return Err(format!("syscall layer: {:?}", report.syscall));
        }

        let both_ways = |path: &str| {
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(path)
        };
        let card =
            both_ways("/dev/zero").map_err(|err| format!("open the granted device: {err}"))?;
        match both_ways("/dev/urandom") {
            Err(err) if err.kind() == ErrorKind::PermissionDenied => {}
            other => {
                return Err(format!(
                    "a device outside the grant opened for writing: {other:?}"
                ))
            }
        }
        // Landlock answers EACCES where the right is missing. ENOTTY is the
        // device saying it has no such request, so the call reached it.
        if terminal_ioctl_error(&card) != Some(libc::ENOTTY) {
            return Err("ioctl did not reach the granted device".into());
        }
        let other = std::fs::File::open("/dev/urandom")
            .map_err(|err| format!("read a system device: {err}"))?;
        match terminal_ioctl_error(&other) {
            Some(libc::EACCES) if withholds_ioctl => {}
            // An older kernel has no ioctl right to withhold; on a newer
            // one, reaching the device means the right was given away.
            Some(libc::ENOTTY) if !withholds_ioctl => {
                eprintln!("this kernel does not refuse ioctl on a device");
            }
            errno => {
                return Err(format!(
                    "ioctl outside the grant: {errno:?} with Landlock version {landlock_version}"
                ))
            }
        }

        // The driver's socket: created, bound, listening.
        let kind = libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK;
        let listener = open_socket(libc::AF_UNIX, kind)
            .map_err(|err| format!("the driver's socket: {err}"))?;
        let name = format!("bookclerk-gpu-test-{}", std::process::id());
        let (address, length) = abstract_address(name.as_bytes());
        let address = std::ptr::addr_of!(address).cast::<libc::sockaddr>();
        // SAFETY: `address` points at `length` initialised bytes for each call.
        unsafe {
            check(libc::c_long::from(libc::bind(
                listener.as_raw_fd(),
                address,
                length,
            )))
            .map_err(|err| format!("bind: {err}"))?;
            check(libc::c_long::from(libc::listen(listener.as_raw_fd(), 8)))
                .map_err(|err| format!("listen: {err}"))?;
        }
        // And nothing that would let it carry a byte.
        let caller =
            open_socket(libc::AF_UNIX, kind).map_err(|err| format!("second socket: {err}"))?;
        // SAFETY: as above; `accept` and `accept4` take null for "no address".
        unsafe {
            expect_eperm(
                "connect",
                check(libc::c_long::from(libc::connect(
                    caller.as_raw_fd(),
                    address,
                    length,
                ))),
            )?;
            let null = std::ptr::null_mut();
            let none = std::ptr::null_mut();
            expect_eperm(
                "accept",
                check(libc::c_long::from(libc::accept(
                    listener.as_raw_fd(),
                    null,
                    none,
                ))),
            )?;
            expect_eperm(
                "accept4",
                check(libc::c_long::from(libc::accept4(
                    listener.as_raw_fd(),
                    null,
                    none,
                    0,
                ))),
            )?;
            expect_eperm(
                "a protocol of its own",
                check(libc::c_long::from(libc::socket(libc::AF_UNIX, kind, 1))),
            )?;
        }
        for family in FAMILIES {
            for kind in [libc::SOCK_STREAM, libc::SOCK_DGRAM, libc::SOCK_RAW] {
                expect_eperm(
                    &format!("socket({family}, {kind})"),
                    open_socket(family, kind),
                )?;
            }
            if family != libc::AF_UNIX {
                expect_eperm(
                    &format!("socket({family}, seqpacket)"),
                    open_socket(family, libc::SOCK_SEQPACKET),
                )?;
            }
        }
        // The link to the host is a connected pair, and still works.
        let (mut near, mut far) =
            UnixStream::pair().map_err(|err| format!("socket pair: {err}"))?;
        std::io::Write::write_all(&mut near, b"ping").map_err(|err| format!("send: {err}"))?;
        let mut heard = [0u8; 4];
        std::io::Read::read_exact(&mut far, &mut heard).map_err(|err| format!("receive: {err}"))?;
        Ok(())
    }

    /// Runs `role` beside two listening host sockets and expects it to pass.
    fn run_beside_host_sockets(role: &str) {
        if !backend_enforces_filesystem() {
            eprintln!("skipping: no confinement on this host");
            return;
        }
        let jail = tempfile::tempdir().expect("tempdir");
        let host = tempfile::tempdir().expect("tempdir");
        let _stream = UnixListener::bind(host.path().join(HOST_STREAM)).expect("bind stream");
        let _datagram = UnixDatagram::bind(host.path().join(HOST_DATAGRAM)).expect("bind datagram");

        let output = run_helper(role, jail.path(), host.path());
        assert!(
            output.status.success(),
            "helper failed\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
    }

    #[test]
    fn a_native_guest_reaches_no_host_socket() {
        run_beside_host_sockets("linux_guest_sockets");
    }

    #[test]
    fn a_front_door_reaches_its_own_unix_sockets_only() {
        run_beside_host_sockets("linux_front_door_sockets");
    }

    #[test]
    fn a_gpu_grant_opens_its_devices_and_one_mute_socket() {
        run_beside_host_sockets("linux_gpu_grant");
    }

    #[test]
    fn a_guest_cannot_go_around_the_syscall_filter() {
        run_beside_host_sockets("linux_filter_bypasses");
    }
}
