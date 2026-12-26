//! macOS backend: Seatbelt via `sandbox_init`.
//!
//! `sandbox_init` has carried a deprecation attribute since 10.8, but Apple has
//! published no replacement that works for binaries outside a signed, entitled
//! app bundle. It remains the mechanism Chrome, Bazel, Nix, and Homebrew ship,
//! and the kernel enforcement behind it is not deprecated. App Sandbox
//! entitlements plus an `SMAppService` XPC helper would be the supported path
//! once Bookclerk ships a signed bundle; that is not the case today.
//!
//! The profile here is deliberately broader than the Linux Landlock policy.
//! dyld, Mach bootstrap, and the system trust store need enough read access
//! that a true deny-default filesystem view will not launch a process.

#![allow(unsafe_code)] // sandbox_init is a C entry point.

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int};
use std::path::{Path, PathBuf};

use crate::{Capabilities, LayerStatus, NetPolicy, Policy, Report, SandboxError};

/// Backend name reported in diagnostics.
pub const BACKEND: &str = "seatbelt";

#[link(name = "sandbox")]
unsafe extern "C" {
    fn sandbox_init(profile: *const c_char, flags: u64, errorbuf: *mut *mut c_char) -> c_int;
    fn sandbox_free_error(errorbuf: *mut c_char);
}

/// Character devices a guest may open, and the only ones it may `ioctl`.
///
/// The rest of `/dev` stays closed. It holds the terminals (`/dev/tty`,
/// `/dev/ttys*`): `TIOCSTI` on a descriptor opened read-only queues input as if
/// it had been typed, so a guest that shared a terminal with the host could have
/// run a command outside the jail.
const DEVICE_NODES: &[&str] = &["/dev/null", "/dev/zero", "/dev/random", "/dev/urandom"];

/// Mach services every jail may look up.
///
/// Looking a service up is the first step of talking to it, so this list bounds
/// the per-user and system daemons a guest can reach. The preferences daemon,
/// the pasteboard, the keychain (`com.apple.SecurityServer`), LaunchServices and
/// everything else unlisted is refused. Logging and user/group lookups are what
/// libSystem itself asks for.
const MACH_SERVICES: &[&str] = &[
    "com.apple.logd",
    "com.apple.system.logger",
    "com.apple.system.opendirectoryd.libinfo",
];

/// Mach services a jail with outbound network may look up as well.
///
/// The first two serve resolver and proxy configuration, the others evaluate a
/// certificate chain. None of them opens the keychain. `trustd` downloads the
/// addresses a certificate names, so a jail without network must not get it: a
/// guest could send data out through a certificate of its own making.
const NETWORK_MACH_SERVICES: &[&str] = &[
    "com.apple.SystemConfiguration.DNSConfiguration",
    "com.apple.SystemConfiguration.configd",
    "com.apple.trustd",
    "com.apple.trustd.agent",
];

/// The Mach service behind file-system change notifications (FSEvents), for a
/// policy that sets [`Policy::file_events`].
const FILE_EVENTS_MACH_SERVICES: &[&str] = &["com.apple.FSEvents"];

/// Read-only paths a macOS process needs to load and resolve names.
///
/// These are the loader's directories, the system frameworks, the package
/// managers' program and library directories, and single files under `/etc`.
/// The parents are not listed on purpose: `/opt/homebrew/var` and
/// `/usr/local/var` hold the data of services the same user runs,
/// `/opt/homebrew/etc` and `/usr/local/etc` their configuration, and `/Library`
/// the preferences and support files of every installed application.
pub fn system_read_paths() -> &'static [&'static str] {
    &[
        "/usr/bin",
        "/usr/lib",
        "/usr/libexec",
        "/usr/sbin",
        "/usr/share",
        "/bin",
        "/sbin",
        "/System/Library",
        // The dyld shared cache.
        "/System/Cryptexes",
        "/System/Volumes/Preboot/Cryptexes",
        // Rosetta's runtime, and frameworks a guest may link (Python's).
        "/Library/Apple",
        "/Library/Frameworks",
        "/dev/null",
        "/dev/zero",
        "/dev/random",
        "/dev/urandom",
        "/etc/ssl",
        "/etc/hosts",
        "/etc/resolv.conf",
        "/etc/protocols",
        "/etc/services",
        "/etc/passwd",
        "/etc/group",
        "/etc/localtime",
        "/private/var/db/mds",
        // Which shell `/bin/sh` runs.
        "/private/var/select",
        // Homebrew on Apple silicon.
        "/opt/homebrew/bin",
        "/opt/homebrew/sbin",
        "/opt/homebrew/lib",
        "/opt/homebrew/libexec",
        "/opt/homebrew/share",
        "/opt/homebrew/opt",
        "/opt/homebrew/Cellar",
        "/opt/homebrew/Frameworks",
        "/opt/homebrew/etc/openssl@3",
        "/opt/homebrew/etc/ca-certificates",
        // Homebrew on Intel, and software installed by hand.
        "/usr/local/bin",
        "/usr/local/sbin",
        "/usr/local/lib",
        "/usr/local/libexec",
        "/usr/local/share",
        "/usr/local/opt",
        "/usr/local/Cellar",
        "/usr/local/Frameworks",
        "/usr/local/etc/openssl@3",
        "/usr/local/etc/ca-certificates",
        // MacPorts.
        "/opt/local/bin",
        "/opt/local/sbin",
        "/opt/local/lib",
        "/opt/local/libexec",
        "/opt/local/share",
        "/opt/local/Library/Frameworks",
        "/opt/local/etc/openssl",
    ]
}

/// Paths from the system set that must be writable, not just readable.
///
/// See the Linux backend for why `/dev/null` is the only entry.
pub fn system_write_paths() -> &'static [&'static str] {
    &["/dev/null"]
}

/// Reports which Seatbelt layers this backend can enforce for the current host.
pub fn capabilities() -> Capabilities {
    Capabilities {
        backend: BACKEND,
        filesystem: true,
        // Guests are confined by self-confine + exec in bookclerk-jail.
        spawn_filesystem: false,
        // Seatbelt gates operations, not syscall numbers. There is no seccomp
        // equivalent, so we do not claim one.
        syscall: false,
        network: true,
        detail: "seatbelt sandbox_init (deprecated by Apple, no replacement for \
                 non-bundled binaries)"
            .to_string(),
    }
}

/// Applies the Seatbelt profile for `policy` to the current process.
///
/// # Errors
///
/// Returns [`SandboxError`] when an allowlist path cannot be written into a
/// profile (see [`escape_sbpl`]) or `sandbox_init` rejects it.
pub fn confine_current_process(policy: &Policy) -> Result<Report, SandboxError> {
    let profile = build_profile(policy)?;
    let c_profile = CString::new(profile)
        .map_err(|_| SandboxError::backend(policy.label(), "profile contains an interior NUL"))?;

    let mut err: *mut c_char = std::ptr::null_mut();
    let rc = unsafe { sandbox_init(c_profile.as_ptr(), 0, &mut err) };
    if rc != 0 {
        let detail = if err.is_null() {
            "sandbox_init failed without an error message".to_string()
        } else {
            let message = unsafe { CStr::from_ptr(err) }
                .to_string_lossy()
                .into_owned();
            unsafe { sandbox_free_error(err) };
            message
        };
        return Err(SandboxError::backend(policy.label(), detail));
    }

    let network = match policy.net_policy() {
        NetPolicy::Full => LayerStatus::NotRequested,
        NetPolicy::Deny | NetPolicy::LocalIpc | NetPolicy::Outbound => LayerStatus::Enforced,
    };

    Ok(Report {
        label: policy.label().to_string(),
        backend: BACKEND,
        filesystem: LayerStatus::Partial(
            "seatbelt profile is broader than the Linux policy (dyld and Mach \
             bootstrap require it)"
                .to_string(),
        ),
        // Not a gap: the profile is `(deny default)`, so the operations the
        // Linux seccomp list exists to block — `exec`, sockets, ptrace — are
        // already refused unless explicitly allowed above. There is simply no
        // syscall-number filter to report.
        syscall: LayerStatus::NotApplicable(
            "seatbelt gates operation classes, not syscall numbers; (deny default) \
             already refuses exec and unlisted operations"
                .to_string(),
        ),
        network,
        // Seatbelt has no memory / CPU rate / pids controls. Not a silent gap:
        // we never claim Enforced. Required still passes (like syscall).
        resources: if policy.has_resource_limits() {
            LayerStatus::NotApplicable(
                "macOS Seatbelt enforces filesystem/network only; memory/CPU/pids \
                 are unsupported (no fake enforcement)"
                    .into(),
            )
        } else {
            LayerStatus::NotRequested
        },
    })
}

/// Builds the Seatbelt profile text for `policy` (deny-default SBPL).
///
/// # Errors
///
/// Returns [`SandboxError`] when an allowlist path cannot be named exactly in a
/// profile (see [`escape_sbpl`]).
fn build_profile(policy: &Policy) -> Result<String, SandboxError> {
    let mut out = String::from("(version 1)\n(deny default)\n");

    // Process and IPC primitives the Rust runtime and dyld need.
    // A process that may not exec may not fork either: a child could outlive
    // the kill that ends its parent. Threads need no permission.
    if policy.exec_allowed() {
        out.push_str("(allow process-fork)\n");
    }
    // A process and whatever it starts share one sandbox, so this lets the
    // launcher stop its workerd (`target self` refuses that with EPERM, which
    // left both running after the host died) and reaches nothing outside.
    out.push_str("(allow signal (target same-sandbox))\n");
    // This also answers `KERN_PROCARGS2`: the arguments and environment of any
    // process of the same user. Leaving `sysctl-read` out, or denying the name,
    // does not stop it, because the kernel does not ask the sandbox about it.
    out.push_str("(allow sysctl-read)\n");
    out.push_str("(allow file-read-metadata)\n");
    push_names(&mut out, "file-ioctl", "literal", DEVICE_NODES);
    push_names(&mut out, "mach-lookup", "global-name", MACH_SERVICES);
    if policy.file_events_allowed() {
        push_names(
            &mut out,
            "mach-lookup",
            "global-name",
            FILE_EVENTS_MACH_SERVICES,
        );
    }

    let label = policy.label();
    let reads = policy.resolved_reads();
    let writes = policy.resolved_writes();

    if policy.exec_allowed() {
        out.push_str("(allow process-exec)\n");
        // Mapping an executable image is a distinct operation from reading the
        // file, and `(deny default)` refuses it. Reading `/bin/sh` is therefore
        // not enough to run it: the kernel maps the image and the dyld shared
        // cache before any user code exists to report a problem, so the exec'd
        // program dies silently instead of returning EPERM. That is invisible to
        // a process that finished its own dyld work *before* confining itself,
        // which is why only the launcher's hand-off hits it.
        //
        // Scoped to the paths already readable, so this grants no new visibility
        // — only the right to treat what is readable as an executable image.
        push_paths(&mut out, "file-map-executable", &reads, &writes, label)?;
        // dyld still needs to list "/" to locate the shared cache before the
        // handoff target runs; without this the exec'd program SIGABRTs silently.
        out.push_str("(allow file-read-data (literal \"/\"))\n");
    }

    match policy.net_policy() {
        // `LocalIpc` is `Deny` here: only the Unix socket paths below.
        NetPolicy::Deny | NetPolicy::LocalIpc => {}
        NetPolicy::Outbound => {
            push_network_support(&mut out);
            // Unfiltered, the operation also covers every Unix socket the user
            // can open: an ssh-agent, a container engine. Beside IP only the
            // resolver's socket is reachable.
            out.push_str(
                "(allow network-outbound\n  (remote ip \"*:*\")\n  \
                 (literal \"/private/var/run/mDNSResponder\")\n)\n",
            );
        }
        NetPolicy::Full => {
            push_network_support(&mut out);
            out.push_str("(allow network-outbound)\n");
            out.push_str("(allow network-inbound)\n");
            out.push_str("(allow network-bind)\n");
        }
    }

    push_paths(&mut out, "file-read*", &reads, &[], label)?;
    // Writable paths must also be readable; SBPL treats the two separately.
    push_paths(&mut out, "file-read* file-write*", &writes, &[], label)?;
    // Pathname Unix sockets are files in SBPL's eyes but gated by the network
    // operations, which the rules above scope to IP (or not at all). A path
    // filter never matches an IP socket, so this grants no TCP/UDP reach.
    //
    // `unix_socket_dirs = None` keeps the historical writable-path rule so
    // isolate workerd (`granted.sock` under scratch) stays green until the
    // host sets an explicit list. `Some(dirs)` is the sibling-sandbox contract:
    // the gateway names its session directory, and the Deny guest names only
    // its private IPC directory (the Postgres mediator).
    let uds = match policy.unix_socket_dirs_opt() {
        Some(dirs) => crate::resolve_all(dirs.iter().map(std::path::PathBuf::as_path)),
        None => writes.clone(),
    };
    push_paths(&mut out, "network-bind network-outbound", &uds, &[], label)?;

    Ok(out)
}

/// Emits what resolving a name and checking a certificate need beside sockets.
///
/// The two socket families are how the resolver watches interfaces and routes
/// (`SYSPROTO_CONTROL` is protocol 2). Every other special family stays refused,
/// and a jail without network gets none.
fn push_network_support(out: &mut String) {
    push_names(out, "mach-lookup", "global-name", NETWORK_MACH_SERVICES);
    out.push_str(
        "(allow system-socket\n  \
         (require-all (socket-domain AF_SYSTEM) (socket-protocol 2))\n  \
         (socket-domain AF_ROUTE)\n)\n",
    );
}

/// Emits `(allow <operation> (<filter> "<name>")…)` for fixed names.
///
/// `names` are constants of this module without quotes or backslashes, so they
/// need no escaping. An empty list emits nothing, for the reason given on
/// [`push_paths`].
fn push_names(out: &mut String, operation: &str, filter: &str, names: &[&str]) {
    if names.is_empty() {
        return;
    }
    out.push_str("(allow ");
    out.push_str(operation);
    out.push('\n');
    for name in names {
        out.push_str("  (");
        out.push_str(filter);
        out.push_str(" \"");
        out.push_str(name);
        out.push_str("\")\n");
    }
    out.push_str(")\n");
}

/// Emit `(allow <operations> …paths)`, or nothing when no path qualifies.
///
/// An operation with no filter allows it everywhere, so an empty allowlist must
/// produce no rule at all rather than an unfiltered grant.
///
/// # Errors
///
/// Returns [`SandboxError`] when a path cannot be named exactly (see
/// [`escape_sbpl`]).
fn push_paths(
    out: &mut String,
    operations: &str,
    first: &[PathBuf],
    second: &[PathBuf],
    label: &str,
) -> Result<(), SandboxError> {
    if first.is_empty() && second.is_empty() {
        return Ok(());
    }
    out.push_str("(allow ");
    out.push_str(operations);
    out.push('\n');
    for path in first.iter().chain(second) {
        push_path(out, path, label)?;
    }
    out.push_str(")\n");
    Ok(())
}

/// Emit a filter for one allowlist entry.
///
/// `subpath` is a prefix match, which is what a directory needs. A single file
/// gets `literal` so the rule cannot also match a sibling whose name merely
/// starts with the same characters.
///
/// # Errors
///
/// Returns [`SandboxError`] when the path cannot be named exactly (see
/// [`escape_sbpl`]).
fn push_path(out: &mut String, path: &Path, label: &str) -> Result<(), SandboxError> {
    let escaped = escape_sbpl(path).ok_or_else(|| {
        SandboxError::backend(
            label,
            format!(
                "allowlist path {path:?} cannot be named in a Seatbelt profile \
                 (it holds a line break or NUL, or is not UTF-8)"
            ),
        )
    })?;
    let filter = if path.is_dir() { "subpath" } else { "literal" };
    out.push_str("  (");
    out.push_str(filter);
    out.push_str(" \"");
    out.push_str(&escaped);
    out.push_str("\")\n");
    Ok(())
}

/// Escape a path for an SBPL string literal.
///
/// Inside a literal only the quote and the backslash are special, so
/// parentheses and semicolons stay as they are. A rule must name exactly the
/// path it was asked for: rewriting it would refuse the real directory and
/// grant a different one that may exist.
///
/// # Returns
///
/// The escaped text, or `None` for a path with a line break or NUL, or one that
/// is not UTF-8, none of which a profile can spell. The caller then fails the
/// launch.
fn escape_sbpl(path: &Path) -> Option<String> {
    let path = path.to_str()?;
    let mut out = String::with_capacity(path.len());
    for ch in path.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' | '\r' | '\0' => return None,
            other => out.push(other),
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The profile for `policy`, whose paths are all expressible.
    fn profile_for(policy: &Policy) -> String {
        build_profile(policy).expect("profile")
    }

    /// The path filters of one `(allow …)` rule.
    ///
    /// Path lines end in `")` , so the rule's own closing paren is the only one
    /// sitting alone on a line.
    fn rule_body<'a>(profile: &'a str, operations: &str) -> &'a str {
        let marker = format!("(allow {operations}\n");
        let start = profile
            .find(&marker)
            .unwrap_or_else(|| panic!("no {operations} rule in:\n{profile}"))
            + marker.len();
        let body = &profile[start..];
        &body[..body.find("\n)\n").expect("rule should close")]
    }

    #[test]
    fn profile_is_deny_default() {
        let profile = profile_for(&Policy::new("test").system_paths(false));
        assert!(profile.starts_with("(version 1)\n(deny default)\n"));
    }

    #[test]
    fn deny_net_omits_network_rules() {
        let profile = profile_for(&Policy::new("test").system_paths(false));
        assert!(!profile.contains("network-outbound"));
    }

    #[test]
    fn outbound_net_allows_outbound_only() {
        let profile = profile_for(
            &Policy::new("test")
                .system_paths(false)
                .net(NetPolicy::Outbound),
        );
        let outbound = rule_body(&profile, "network-outbound");
        assert!(outbound.contains("(remote ip \"*:*\")"), "{profile}");
        assert!(!profile.contains("(allow network-outbound)"), "{profile}");
        assert!(!profile.contains("network-inbound"));
    }

    #[test]
    fn unix_sockets_default_to_writable_paths_until_the_host_lists_them() {
        let dir = tempfile::tempdir().expect("tempdir");
        for net in [NetPolicy::Deny, NetPolicy::Outbound] {
            let profile = profile_for(
                &Policy::new("test")
                    .system_paths(false)
                    .write(dir.path())
                    .net(net),
            );
            let body = rule_body(&profile, "network-bind network-outbound");
            assert!(body.contains("(subpath "), "{profile}");
            assert!(!body.contains("ip "), "{profile}");
            if net == NetPolicy::Deny {
                assert!(!profile.contains("(allow network-outbound)"), "{profile}");
                assert!(
                    !profile.contains("(allow network-bind (local ip"),
                    "{profile}"
                );
            }
        }
        let profile = profile_for(&Policy::new("test").system_paths(false));
        assert!(!profile.contains("network-bind"), "{profile}");
    }

    #[test]
    fn unix_sockets_are_scoped_to_unix_socket_dirs_when_set() {
        let writes = tempfile::tempdir().expect("writes");
        let sockets = tempfile::tempdir().expect("sockets");
        let profile = profile_for(
            &Policy::new("test")
                .system_paths(false)
                .write(writes.path())
                .unix_socket_dirs(Some(vec![sockets.path().to_path_buf()])),
        );
        let body = rule_body(&profile, "network-bind network-outbound");
        let physical = std::fs::canonicalize(sockets.path()).expect("canonicalize");
        assert!(
            body.contains(&physical.display().to_string()),
            "UDS rule should name the session dir: {profile}"
        );
        let write_physical = std::fs::canonicalize(writes.path()).expect("canonicalize writes");
        assert!(
            !body.contains(&write_physical.display().to_string()),
            "UDS must not cover every writable path when unix_socket_dirs is set: {profile}"
        );
        let none = profile_for(
            &Policy::new("test")
                .system_paths(false)
                .write(writes.path())
                .unix_socket_dirs(Some(Vec::new())),
        );
        assert!(
            !none.contains("network-bind network-outbound"),
            "empty unix_socket_dirs grants no UDS: {none}"
        );
    }

    #[test]
    fn writable_paths_are_also_readable() {
        let dir = tempfile::tempdir().expect("tempdir");
        let profile = profile_for(&Policy::new("test").system_paths(false).write(dir.path()));
        assert!(profile.contains("(allow file-read* file-write*"));
    }

    #[test]
    fn directories_get_subpath_and_files_get_literal() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("book.m4b");
        std::fs::write(&file, b"audio").expect("write fixture");

        let profile = profile_for(
            &Policy::new("test")
                .system_paths(false)
                .read(&file)
                .write(dir.path()),
        );
        assert!(profile.contains("(literal \""), "{profile}");
        assert!(profile.contains("(subpath \""), "{profile}");
    }

    /// `TMPDIR` on macOS is under `/var/folders`, and `/var` is a symlink to
    /// `/private/var`. Seatbelt matches physical paths, so a rule written
    /// against the `/var` spelling matches nothing and the job fails with
    /// EPERM despite a report that says the jail engaged.
    #[test]
    fn profile_paths_are_physical() {
        let dir = tempfile::tempdir().expect("tempdir");
        let profile = profile_for(&Policy::new("test").system_paths(false).write(dir.path()));
        let physical = std::fs::canonicalize(dir.path()).expect("canonicalize");
        assert!(
            profile.contains(&physical.display().to_string()),
            "profile should name the physical path {}: {profile}",
            physical.display()
        );
    }

    #[test]
    fn escape_keeps_every_character_of_the_path() {
        let escape = |path: &str| escape_sbpl(Path::new(path));
        assert_eq!(
            escape("/tmp/Books (new); old").as_deref(),
            Some("/tmp/Books (new); old")
        );
        assert_eq!(escape("/tmp/a\"b").as_deref(), Some("/tmp/a\\\"b"));
        assert_eq!(escape("/tmp/a\\b").as_deref(), Some("/tmp/a\\\\b"));
    }

    /// A path the profile cannot spell stops the launch; it is never rewritten.
    #[test]
    fn an_inexpressible_path_fails_the_profile() {
        use std::os::unix::ffi::OsStrExt;

        for bad in [&b"/tmp/a\nb"[..], b"/tmp/a\rb", b"/tmp/a\0b", b"/tmp/\xff"] {
            let path = Path::new(std::ffi::OsStr::from_bytes(bad));
            assert_eq!(escape_sbpl(path), None, "{path:?}");
        }

        let dir = tempfile::tempdir().expect("tempdir");
        let odd = dir.path().join("line\nbreak");
        std::fs::create_dir(&odd).expect("create dir");
        let err = build_profile(&Policy::new("test").system_paths(false).write(&odd))
            .expect_err("a line break cannot be spelled");
        assert!(err.to_string().contains("Seatbelt profile"), "{err}");
    }

    /// Terminals live under `/dev`, so only the named devices may be opened or
    /// take an `ioctl`.
    #[test]
    fn only_the_named_devices_are_reachable() {
        let profile = profile_for(&Policy::new("test").allow_exec(true));
        assert!(!profile.contains("\"/dev\""), "{profile}");
        assert!(!profile.contains("/dev/tty"), "{profile}");
        let ioctl = rule_body(&profile, "file-ioctl");
        assert_eq!(ioctl.lines().count(), DEVICE_NODES.len(), "{ioctl}");
        for node in DEVICE_NODES {
            assert!(system_read_paths().contains(node), "{node}");
        }
    }

    #[test]
    fn mach_lookup_is_an_allowlist_that_grows_only_with_the_network() {
        for (net, networked) in [
            (NetPolicy::Deny, false),
            (NetPolicy::LocalIpc, false),
            (NetPolicy::Outbound, true),
            (NetPolicy::Full, true),
        ] {
            let profile = profile_for(&Policy::new("test").net(net));
            assert!(!profile.contains("(allow mach-lookup)"), "{profile}");
            assert!(!profile.contains("mach-register"), "{profile}");
            assert!(!profile.contains("(allow system-socket)"), "{profile}");
            assert_eq!(profile.contains("com.apple.trustd"), networked, "{net:?}");
            assert_eq!(profile.contains("system-socket"), networked, "{net:?}");
        }
    }

    /// Package managers keep the data and configuration of the user's own
    /// services beside their libraries.
    #[test]
    fn the_system_set_leaves_out_other_programs_data() {
        for parent in [
            "/usr",
            "/usr/local",
            "/usr/local/etc",
            "/usr/local/var",
            "/opt/homebrew",
            "/opt/homebrew/etc",
            "/opt/homebrew/var",
            "/opt/local",
            "/Library",
            "/System",
            "/System/Volumes",
            "/etc",
            "/private/etc",
            "/dev",
        ] {
            assert!(!system_read_paths().contains(&parent), "{parent}");
        }
    }

    #[test]
    fn file_events_are_opt_in() {
        let without = profile_for(&Policy::new("test"));
        assert!(!without.contains("com.apple.FSEvents"), "{without}");
        let with = profile_for(&Policy::new("test").file_events(true));
        assert!(
            with.contains("(allow mach-lookup\n  (global-name \"com.apple.FSEvents\")\n)"),
            "{with}"
        );
    }

    #[test]
    fn exec_is_opt_in() {
        let without = profile_for(&Policy::new("test").system_paths(false));
        assert!(!without.contains("process-exec"));
        let with = profile_for(&Policy::new("test").system_paths(false).allow_exec(true));
        assert!(with.contains("(allow process-exec)"));
    }

    /// Reading a program is not enough to run it: the kernel maps the image
    /// before any user code exists, so a missing `file-map-executable` kills the
    /// exec'd program with no diagnostic at all. The grant must cover the system
    /// set, since that is where `/bin/sh` and the dyld cache live.
    #[test]
    fn exec_also_grants_mapping_the_images_it_will_run() {
        let profile = profile_for(&Policy::new("test").allow_exec(true));
        let mapping = rule_body(&profile, "file-map-executable");
        for needed in ["/usr/lib", "/bin"] {
            assert!(
                mapping.contains(&format!("\"{needed}\"")),
                "{needed} should be mappable: {mapping}"
            );
        }
    }

    /// Without exec there is nothing to map, and an unscoped grant would be the
    /// widest rule in the profile.
    #[test]
    fn mapping_is_not_granted_without_exec() {
        let profile = profile_for(&Policy::new("test"));
        assert!(!profile.contains("file-map-executable"), "{profile}");
    }

    #[test]
    fn exec_grants_reading_the_root_directory_and_not_its_contents() {
        let profile = profile_for(&Policy::new("test").allow_exec(true));
        assert!(
            profile.contains("(allow file-read-data (literal \"/\"))"),
            "{profile}"
        );
        assert!(!profile.contains("(subpath \"/\")"), "{profile}");
    }

    /// An operation with no path filter allows it everywhere, which would turn
    /// an empty allowlist into the opposite of what it says.
    #[test]
    fn an_empty_allowlist_emits_no_rule_rather_than_an_unfiltered_one() {
        let profile = profile_for(&Policy::new("test").system_paths(false).allow_exec(true));
        assert!(!profile.contains("file-read*"), "{profile}");
        assert!(!profile.contains("file-write*"), "{profile}");
        assert!(!profile.contains("file-map-executable"), "{profile}");
    }
}
