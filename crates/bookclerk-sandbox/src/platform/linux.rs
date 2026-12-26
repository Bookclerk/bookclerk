//! Linux backend: Landlock filesystem allowlist plus a seccomp-bpf filter.
//!
//! Both mechanisms are unprivileged. Neither needs user namespaces, which are
//! restricted by default on Ubuntu 23.10+ and so cannot be relied on.

#![allow(unsafe_code)] // prctl and the Landlock ABI probe are raw syscalls.

use std::path::Path;

use landlock::{
    path_beneath_rules, Access, AccessFs, AccessNet, CompatLevel, Compatible, RestrictionStatus,
    Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetStatus, Scope, ABI,
};
use seccompiler::{
    BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition, SeccompFilter,
    SeccompRule, TargetArch,
};

use crate::{Capabilities, LayerStatus, NetPolicy, Policy, Report, SandboxError};

/// Backend name reported in diagnostics.
pub const BACKEND: &str = "landlock+seccomp";

/// Highest Landlock ABI whose semantics we have tested against.
///
/// Requesting a level the kernel does not have is safe — the ruleset is built
/// with [`CompatLevel::BestEffort`] and the result is checked — but pinning a
/// vetted ceiling keeps a future kernel from silently applying access rights we
/// have never exercised.
const VETTED_ABI: ABI = ABI::V6;

/// Read-only paths every Linux process needs: the loader, shared libraries, the
/// CA bundle, and resolver configuration.
///
/// `/etc/ssl` alone is not enough on openSUSE/SLE: `ca-bundle.pem` and `certs/`
/// are symlinks into `/var/lib/ca-certificates`, and Landlock evaluates the
/// symlink target. Without that directory, `reqwest`/`rustls` fail at
/// `Client::build()` with a opaque "builder error", which breaks Discover
/// catalog search (and any other HTTPS) inside the guest jail.
///
/// `/proc` is deliberately absent. A same-uid process that can read
/// `/proc/<pid>/environ` or `/proc/<pid>/fd` defeats the environment scrub and
/// can reach the daemon's open database handle, so only `/proc/self` is
/// granted.
pub fn system_read_paths() -> &'static [&'static str] {
    &[
        "/usr",
        "/lib",
        "/lib64",
        "/lib32",
        "/bin",
        "/sbin",
        "/etc/ssl",
        "/etc/ca-certificates",
        "/etc/ca-certificates.conf",
        "/etc/pki",
        // openSUSE / SLE (and some others): real CA bundle lives here.
        "/var/lib/ca-certificates",
        "/etc/resolv.conf",
        "/etc/hosts",
        "/etc/nsswitch.conf",
        "/etc/localtime",
        "/etc/ld.so.cache",
        "/etc/ld.so.conf",
        "/etc/ld.so.conf.d",
        "/dev/null",
        "/dev/zero",
        "/dev/urandom",
        "/dev/random",
        "/dev/full",
        "/proc/self",
        "/sys/devices/system/cpu",
    ]
}

/// Paths from the system set that must be writable, not just readable.
///
/// Only `/dev/null` qualifies. Discarding output by redirecting to it is so
/// ordinary — a shell redirect, a library silencing a logger — that a read-only
/// grant reads as a broken jail rather than as policy. The other character
/// devices in the read set stay read-only because nothing writes to them on
/// purpose.
pub fn system_write_paths() -> &'static [&'static str] {
    &["/dev/null"]
}

/// Query the kernel's Landlock ABI level.
///
/// Returns `Ok(0)` when Landlock is compiled in but disabled, and `Err` when
/// the syscall is missing entirely.
fn probe_abi() -> Result<i32, i32> {
    // landlock_create_ruleset(NULL, 0, LANDLOCK_CREATE_RULESET_VERSION)
    const LANDLOCK_CREATE_RULESET_VERSION: u32 = 1;
    let rc = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<libc::c_void>(),
            0_usize,
            LANDLOCK_CREATE_RULESET_VERSION,
        )
    };
    if rc < 0 {
        Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(-1))
    } else {
        Ok(i32::try_from(rc).unwrap_or(i32::MAX))
    }
}

/// Reports Landlock ABI, seccomp, and whether filesystem/network confinement is available.
pub fn capabilities() -> Capabilities {
    let (filesystem, detail) = match probe_abi() {
        Ok(abi) if abi >= 1 => (true, format!("landlock ABI v{abi}")),
        Ok(_) => (false, "landlock present but reports ABI v0".to_string()),
        Err(errno) => (
            false,
            format!("landlock unavailable (landlock_create_ruleset errno {errno})"),
        ),
    };
    Capabilities {
        backend: BACKEND,
        filesystem,
        // Guests are confined by self-confine + exec in bookclerk-jail.
        spawn_filesystem: false,
        // seccomp-bpf has been unconditional on supported kernels for a decade.
        syscall: true,
        network: filesystem,
        detail,
    }
}

/// Applies cgroup ceilings, Landlock, and seccomp to this process; fails closed on FS/net.
pub fn confine_current_process(policy: &Policy) -> Result<Report, SandboxError> {
    // Resolve before touching the kernel so a bad path fails loudly first.
    let reads = policy.resolved_reads();
    let writes = policy.resolved_writes();

    // Resource ceilings before Landlock/seccomp. Failure is NotApplicable
    // (best-effort); Required still hinges on FS/net, not on a writable cgroup.
    let resources = apply_cgroup_v2_limits(policy);

    let (filesystem, landlock_network) = apply_landlock(policy, &reads, &writes)?;
    let syscall = apply_seccomp(policy)?;

    let network = combine_network_status(policy.net_policy(), landlock_network);

    Ok(Report {
        label: policy.label().to_string(),
        backend: BACKEND,
        filesystem,
        syscall,
        network,
        resources,
    })
}

/// Best-effort cgroup v2 `memory.max` / `cpu.max` / `pids.max` when Spec asked.
///
/// Returns [`LayerStatus::NotRequested`] when no resource fields are set (native
/// guests keep prior behavior). A missing or unwritable hierarchy is
/// [`NotApplicable`] — same posture as macOS Seatbelt: we never claim
/// `Enforced`, and [`Enforcement::Required`] still passes on FS/net. Callers that
/// demand resource enforcement for CI use dedicated tests / env knobs rather
/// than failing every Required guest when the host cannot delegate a leaf.
fn apply_cgroup_v2_limits(policy: &Policy) -> LayerStatus {
    if !policy.has_resource_limits() {
        return LayerStatus::NotRequested;
    }
    let limits = policy.resource_limits();
    match try_apply_cgroup_v2(&limits, policy.cgroup_dir_opt()) {
        Ok(()) => LayerStatus::Enforced,
        Err(detail) => {
            let detail = friendly_cgroup_error(detail);
            if cgroup_controllers_not_delegated(&detail) {
                tracing::debug!(
                    label = %policy.label(),
                    error = %detail,
                    "cgroup v2 resource limits not applied"
                );
            } else {
                tracing::warn!(
                    label = %policy.label(),
                    error = %detail,
                    "cgroup v2 resource limits not applied"
                );
            }
            LayerStatus::NotApplicable(detail)
        }
    }
}

/// Try to place this process into a **child** cgroup with the requested ceilings.
///
/// Never writes limits onto the current/parent cgroup: that would throttle
/// siblings (and in CI, the whole job) sharing the runner slice.
///
/// When `join` is set (host-created session leaf), this process moves into
/// that directory and does **not** rewrite limits — the host already wrote
/// the aggregate memory/CPU/pids ceilings.
fn try_apply_cgroup_v2(limits: &crate::ResourceLimits, join: Option<&Path>) -> Result<(), String> {
    if let Some(dir) = join {
        if !dir.is_dir() {
            return Err(format!("cgroup_dir {} is not a directory", dir.display()));
        }
        return move_self_into_cgroup(dir);
    }

    let root = Path::new("/sys/fs/cgroup");
    if !root.join("cgroup.controllers").is_file() {
        return Err("cgroup v2 not mounted at /sys/fs/cgroup".into());
    }

    let current_rel = current_cgroup_v2_path()?;
    let parent = if current_rel.is_empty() || current_rel == "/" {
        root.to_path_buf()
    } else {
        root.join(current_rel.trim_start_matches('/'))
    };
    if !parent.is_dir() {
        return Err(format!(
            "current cgroup path {} is missing under /sys/fs/cgroup",
            parent.display()
        ));
    }

    // Prefer a dedicated leaf so we do not fight "no internal processes".
    let child_name = format!("bookclerk-{}", std::process::id());
    let child = parent.join(&child_name);

    // Enable controllers on the parent when possible (may fail if parent still
    // has processes — then child create fails closed below).
    let _ = enable_subtree_controllers(&parent);

    match std::fs::create_dir(&child) {
        Ok(()) => apply_limits_in_child(&child, limits),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            apply_limits_in_child(&child, limits)
        }
        Err(create_err) => Err(format!(
            "could not create child cgroup {}: {create_err} \
             (refusing to write limits onto shared parent {})",
            child.display(),
            parent.display()
        )),
    }
}

/// Writes Spec ceilings into `child` and moves this PID there; removes an empty
/// child directory when the write fails so leftover `bookclerk-<pid>` nodes
/// do not accumulate under an undelegateable parent slice.
fn apply_limits_in_child(child: &Path, limits: &crate::ResourceLimits) -> Result<(), String> {
    match write_cgroup_limits(child, limits).and_then(|()| move_self_into_cgroup(child)) {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = std::fs::remove_dir(child);
            Err(err)
        }
    }
}

/// Rewrites EPERM/EACCES cgroup writes into an operator-facing explanation.
///
/// Desktop app slices (browser/IDE cgroups) and containers without a
/// delegated cgroup often allow creating a child directory but not enabling
/// `memory`/`cpu`/`pids` on `subtree_control`.
/// Filesystem/syscall/network jail still apply; resource caps are best-effort.
fn friendly_cgroup_error(detail: String) -> String {
    if cgroup_permission_denied(&detail) {
        "cgroup resource controllers are not delegated in this slice \
         (common under desktop app scopes and unprivileged containers); \
         filesystem/syscall/network jail still apply"
            .into()
    } else {
        detail
    }
}

/// True when `detail` is the rewritten "controllers not delegated" message.
fn cgroup_controllers_not_delegated(detail: &str) -> bool {
    detail.contains("not delegated in this slice")
}

/// True when a cgroup sysfs write failed with EACCES/EPERM.
fn cgroup_permission_denied(detail: &str) -> bool {
    detail.contains("Permission denied") || detail.contains("Operation not permitted")
}

/// Reads this process's cgroup v2 path from `/proc/self/cgroup` (`0::…`).
fn current_cgroup_v2_path() -> Result<String, String> {
    let raw = std::fs::read_to_string("/proc/self/cgroup")
        .map_err(|err| format!("read /proc/self/cgroup: {err}"))?;
    for line in raw.lines() {
        // v2: `0::/user.slice/...`
        if let Some(path) = line.strip_prefix("0::") {
            return Ok(path.to_string());
        }
    }
    Err("no cgroup v2 entry in /proc/self/cgroup".into())
}

/// Controllers a session leaf wants. `pids` is required for `pids.max`.
const SESSION_CONTROLLERS: [&str; 3] = ["memory", "cpu", "pids"];

/// Enables `memory`/`cpu`/`pids` on the parent cgroup when those controllers exist.
fn enable_subtree_controllers(parent: &Path) -> Result<(), String> {
    let available = std::fs::read_to_string(parent.join("cgroup.controllers"))
        .map_err(|err| format!("read cgroup.controllers: {err}"))?;
    let mut enable = String::new();
    for name in SESSION_CONTROLLERS {
        if available.split_whitespace().any(|c| c == name) {
            if !enable.is_empty() {
                enable.push(' ');
            }
            enable.push('+');
            enable.push_str(name);
        }
    }
    if enable.is_empty() {
        return Err("memory/cpu/pids controllers unavailable".into());
    }
    std::fs::write(parent.join("cgroup.subtree_control"), &enable)
        .map_err(|err| format!("write cgroup.subtree_control ({enable}): {err}"))
}

/// True when `dir/cgroup.procs` lists at least one member.
fn cgroup_populated(dir: &Path) -> bool {
    match std::fs::read_to_string(dir.join("cgroup.procs")) {
        Ok(text) => text.split_whitespace().any(|line| !line.is_empty()),
        Err(_) => true,
    }
}

/// True when `name` is already distributed to children of `dir`.
fn subtree_has_controller(dir: &Path, name: &str) -> bool {
    std::fs::read_to_string(dir.join("cgroup.subtree_control"))
        .map(|text| text.split_whitespace().any(|token| token == name))
        .unwrap_or(false)
}

/// Enables each session controller that `dir` has but does not yet distribute.
///
/// One write per controller: a refused domain controller (`memory`, `cpu` on a
/// populated cgroup) must not block `pids`.
fn enable_session_controllers(dir: &Path) {
    let Ok(available) = std::fs::read_to_string(dir.join("cgroup.controllers")) else {
        return;
    };
    let available: Vec<&str> = available.split_whitespace().collect();
    for name in SESSION_CONTROLLERS {
        if !available.contains(&name) || subtree_has_controller(dir, name) {
            continue;
        }
        let _ = std::fs::write(dir.join("cgroup.subtree_control"), format!("+{name}"));
    }
}

/// Directory name of the host process after it steps out of a populated cgroup.
const HOST_CGROUP_NAME: &str = "bookclerk-host";

/// Error used when this cgroup cannot delegate `pids` without leaving it.
fn delegation_unavailable(parent: &Path, current: &Path) -> String {
    format!(
        "pids controller is not delegated under {} (current cgroup {})",
        parent.display(),
        current.display()
    )
}

/// True when `dir` is the host child created inside an owned cgroup.
fn is_host_cgroup(dir: &Path) -> bool {
    dir.file_name().and_then(|name| name.to_str()) == Some(HOST_CGROUP_NAME)
}

/// Parent pid from `/proc/<pid>/stat`, after the command field.
fn process_ppid(pid: u32) -> Option<u32> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = text.rsplit_once(')')?.1;
    let mut fields = rest.split_whitespace();
    let _state = fields.next()?;
    fields.next()?.parse().ok()
}

/// True when `pid` is `root` or a process-tree descendant of `root`.
fn is_self_or_descendant(pid: u32, root: u32) -> bool {
    if pid == root {
        return true;
    }
    let mut cursor = pid;
    for _ in 0..64 {
        let Some(ppid) = process_ppid(cursor) else {
            return false;
        };
        if ppid == root {
            return true;
        }
        if ppid == 0 || ppid == cursor {
            return false;
        }
        cursor = ppid;
    }
    false
}

/// Moves migrated processes back and deletes a host child this call created.
fn rollback_host_migration(current: &Path, host: &Path, moved: &[u32], created_host: bool) {
    for name in ["memory", "cpu", "pids"] {
        let _ = std::fs::write(current.join("cgroup.subtree_control"), format!("-{name}"));
    }
    for pid in moved {
        let _ = std::fs::write(current.join("cgroup.procs"), pid.to_string());
    }
    if created_host {
        let _ = std::fs::remove_dir(host);
    }
}

/// Directory that will own the session leaf: the current cgroup, or its parent
/// when this process is already in `bookclerk-host`.
///
/// Never walks toward `/sys/fs/cgroup` and never writes `subtree_control` on
/// an ancestor. A populated cgroup is delegated only after this process and
/// its descendants have moved into `bookclerk-host`. A remaining
/// non-descendant restores those moves and refuses the leaf.
fn owned_session_parent(current: &Path) -> Result<std::path::PathBuf, String> {
    if is_host_cgroup(current) {
        let Some(parent) = current.parent() else {
            return Err(delegation_unavailable(current, current));
        };
        if subtree_has_controller(parent, "pids") {
            return Ok(parent.to_path_buf());
        }
        return Err(delegation_unavailable(parent, current));
    }
    if subtree_has_controller(current, "pids") && !cgroup_populated(current) {
        return Ok(current.to_path_buf());
    }
    if !cgroup_populated(current) {
        enable_session_controllers(current);
        if subtree_has_controller(current, "pids") {
            return Ok(current.to_path_buf());
        }
        return Err(delegation_unavailable(current, current));
    }

    let host = current.join(HOST_CGROUP_NAME);
    let created_host = if host.is_dir() {
        false
    } else {
        std::fs::create_dir(&host)
            .map_err(|err| format!("could not create host cgroup {}: {err}", host.display()))?;
        true
    };
    let self_pid = std::process::id();
    let members = match read_cgroup_procs(current) {
        Ok(members) => members,
        Err(err) => {
            if created_host {
                let _ = std::fs::remove_dir(&host);
            }
            return Err(err);
        }
    };
    let mut moved = Vec::new();
    for pid in members {
        if !is_self_or_descendant(pid, self_pid) {
            continue;
        }
        match std::fs::write(host.join("cgroup.procs"), pid.to_string()) {
            Ok(()) => moved.push(pid),
            Err(err) if err.raw_os_error() == Some(libc::ESRCH) => {}
            Err(err) => {
                rollback_host_migration(current, &host, &moved, created_host);
                return Err(format!(
                    "could not move pid {pid} into {}: {err}",
                    host.display()
                ));
            }
        }
    }
    if cgroup_populated(current) {
        rollback_host_migration(current, &host, &moved, created_host);
        return Err(delegation_unavailable(current, current));
    }
    enable_session_controllers(current);
    if !subtree_has_controller(current, "pids") {
        rollback_host_migration(current, &host, &moved, created_host);
        return Err(delegation_unavailable(current, current));
    }
    Ok(current.to_path_buf())
}

/// Writes one controller file.
///
/// On cgroupfs a missing file means that controller was not delegated.
/// [`Ok`]`(false)` records that skip. A temp directory is not cgroupfs, so the
/// write creates the file (unit tests). A present file that cannot be written
/// is an error.
fn write_controller_file(dir: &Path, name: &str, value: &str) -> Result<bool, String> {
    let path = dir.join(name);
    if path.starts_with("/sys/fs/cgroup") && !path.exists() {
        return Ok(false);
    }
    std::fs::write(&path, value).map_err(|err| format!("write {}: {err}", path.display()))?;
    Ok(true)
}

/// Writes `memory.max`, `cpu.max` (100 ms period), and `pids.max` when the policy set them.
///
/// A controller file that does not exist on cgroupfs is skipped. `pids.max` is
/// not optional when `active_processes` is set: the leaf is refused rather than
/// kept without the thread cap. Other skipped controllers are warned and the
/// files that do exist are still written.
fn write_cgroup_limits(dir: &Path, limits: &crate::ResourceLimits) -> Result<(), String> {
    let mut skipped = Vec::new();
    if let Some(bytes) = limits.memory_bytes {
        if !write_controller_file(dir, "memory.max", &bytes.to_string())? {
            skipped.push("memory");
        }
    }
    if let Some(percent) = limits.cpu_rate_percent {
        // cgroup v2 cpu.max: "$MAX $PERIOD" in microseconds. 100ms period;
        // percent is of **one** logical CPU (100 → one core; 200 → two cores).
        const PERIOD_US: u64 = 100_000;
        let pct = u64::from(percent.max(1));
        let quota = PERIOD_US.saturating_mul(pct) / 100;
        if !write_controller_file(dir, "cpu.max", &format!("{quota} {PERIOD_US}"))? {
            skipped.push("cpu");
        }
    }
    if let Some(n) = limits.active_processes {
        if !write_controller_file(dir, "pids.max", &n.to_string())? {
            return Err(
                "pids controller is not delegated; refusing a session leaf without pids.max".into(),
            );
        }
    }
    if !skipped.is_empty() {
        tracing::warn!(
            skipped = %skipped.join(","),
            dir = %dir.display(),
            "cgroup controller not delegated; the remaining limits were applied"
        );
    }
    Ok(())
}

/// Moves this PID into `dir/cgroup.procs` so limits apply only to this leaf.
fn move_self_into_cgroup(dir: &Path) -> Result<(), String> {
    let path = dir.join("cgroup.procs");
    let pid = std::process::id().to_string();
    std::fs::write(&path, &pid).map_err(|err| format!("move pid into {}: {err}", path.display()))
}

/// Create an exclusive session cgroup leaf and write `limits` without moving the caller.
///
/// The host assigns both sibling jails via [`crate::Spec::cgroup_dir`]. The leaf
/// name is the suffix the caller supplies; `create_dir` fails when that name
/// already exists so two sessions never share a leaf. `pids.max` is the thread
/// budget in `limits.active_processes` (not the Windows process baseline).
///
/// The leaf stays inside this process's current cgroup. Bookclerk does not
/// walk to an ancestor or enable controllers there. A populated cgroup gets a
/// `bookclerk-host` child for this process and its descendants; the session
/// leaf is created beside that child. A process that is not a descendant
/// blocks delegation. When this process is already in `bookclerk-host` and the
/// immediate parent delegates `pids`, the leaf is a sibling.
///
/// Failure is best-effort (same posture as `try_apply_cgroup_v2`): callers treat
/// `Err` as not-applicable and fall back to process-group kill, which does not
/// cover a descendant that calls `setsid`. That is not fake enforcement.
///
/// # Errors
///
/// Returns a string when the hierarchy is missing, the leaf already exists, a
/// child cannot be created, `pids` cannot be delegated, or a present limit file
/// cannot be written. A partial directory is removed when writing limits fails.
pub fn create_session_cgroup(
    limits: &crate::ResourceLimits,
    suffix: &str,
) -> Result<std::path::PathBuf, String> {
    let root = Path::new("/sys/fs/cgroup");
    if !root.join("cgroup.controllers").is_file() {
        return Err("cgroup v2 not mounted at /sys/fs/cgroup".into());
    }
    let current_rel = current_cgroup_v2_path()?;
    let current = if current_rel.is_empty() || current_rel == "/" {
        root.to_path_buf()
    } else {
        root.join(current_rel.trim_start_matches('/'))
    };
    if !current.is_dir() {
        return Err(format!(
            "current cgroup path {} is missing under /sys/fs/cgroup",
            current.display()
        ));
    }
    let parent = owned_session_parent(&current)?;
    if !subtree_has_controller(&parent, "pids") {
        return Err(delegation_unavailable(&parent, &current));
    }
    let suffix = suffix
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect::<String>();
    if suffix.is_empty() {
        return Err("session cgroup suffix is empty".into());
    }
    let child_name = format!("bookclerk-session-{suffix}");
    let child = parent.join(&child_name);
    match std::fs::create_dir(&child) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(format!(
                "session cgroup {} already exists; refusing to share a leaf",
                child.display()
            ));
        }
        Err(err) => {
            return Err(format!(
                "could not create session cgroup {}: {err}",
                child.display()
            ));
        }
    }
    if let Err(err) = write_cgroup_limits(&child, limits) {
        let _ = std::fs::remove_dir(&child);
        return Err(err);
    }
    Ok(child)
}

/// Kill every member of `dir` and remove the leaf.
///
/// Writes `cgroup.kill`, which the kernel applies to the whole leaf including
/// tasks that fork while the write runs, then waits until `cgroup.events`
/// reports `populated 0`. This is ownership of the leaf, not a snapshot of
/// numeric pids. A descendant that called `setsid` is still inside the leaf
/// and dies with it. Without a delegated cgroup, process-group kill is a
/// different path and does not own that descendant.
///
/// When `cgroup.kill` is absent, equivalent teardown is unsupported. Bookclerk
/// does not signal pids read from `cgroup.procs`.
///
/// A missing directory is success, so teardown is idempotent.
///
/// # Errors
///
/// Returns a string when `cgroup.kill` is missing or cannot be written, the
/// leaf stays populated, or the empty directory cannot be removed. A missing
/// `cgroup.kill` says equivalent teardown is unsupported.
pub fn destroy_session_cgroup(dir: &Path) -> Result<(), String> {
    if !dir.exists() {
        return Ok(());
    }
    let kill_file = dir.join("cgroup.kill");
    if !kill_file.is_file() {
        return Err("cgroup.kill is missing; equivalent teardown is unsupported".into());
    }
    std::fs::write(&kill_file, "1")
        .map_err(|err| format!("write {}: {err}", kill_file.display()))?;
    wait_until_unpopulated(dir)?;
    match std::fs::remove_dir(dir) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!("remove session cgroup {}: {err}", dir.display())),
    }
}

/// `cgroup.events` `populated` flag. `1` while the leaf or a child has tasks.
fn cgroup_events_populated(dir: &Path) -> Result<bool, String> {
    let path = dir.join("cgroup.events");
    let text =
        std::fs::read_to_string(&path).map_err(|err| format!("read {}: {err}", path.display()))?;
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        if parts.next() == Some("populated") {
            return Ok(parts.next() != Some("0"));
        }
    }
    Err(format!(
        "cgroup.events in {} has no populated key",
        dir.display()
    ))
}

/// Poll `populated 0` so a leaf is empty before `rmdir`.
fn wait_until_unpopulated(dir: &Path) -> Result<(), String> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        if !cgroup_events_populated(dir)? {
            return Ok(());
        }
        if std::time::Instant::now() >= deadline {
            return Err(format!(
                "session cgroup {} still populated after cgroup.kill",
                dir.display()
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// Pids listed in `dir/cgroup.procs`. A missing file is an empty set.
fn read_cgroup_procs(dir: &Path) -> Result<Vec<u32>, String> {
    let path = dir.join("cgroup.procs");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(format!("read {}: {err}", path.display())),
    };
    let mut pids = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let pid = line
            .parse::<u32>()
            .map_err(|err| format!("cgroup.procs pid `{line}`: {err}"))?;
        pids.push(pid);
    }
    Ok(pids)
}

/// Fold Landlock's network result together with what seccomp covers.
///
/// The two mechanisms split the work: Landlock can refuse a TCP `bind` but has
/// no way to express "no sockets at all", so `Deny` is carried entirely by the
/// seccomp filter on `socket(2)`. This is only called once that filter has
/// been applied, so `Deny` is enforced by definition here.
fn combine_network_status(net: NetPolicy, from_landlock: LayerStatus) -> LayerStatus {
    match net {
        NetPolicy::Full => LayerStatus::NotRequested,
        NetPolicy::Deny | NetPolicy::LocalIpc => LayerStatus::Enforced,
        NetPolicy::Outbound => from_landlock,
    }
}

/// Whether a policy needs Landlock to handle `bind`.
///
/// Landlock is the only backend with per-port bind rules, so this question is
/// Landlock's rather than the policy's. `Full` asks for no restriction and `Deny`
/// is carried by refusing sockets outright, so neither needs a bind rule.
fn restricts_bind(net: NetPolicy) -> bool {
    matches!(net, NetPolicy::Outbound)
}

/// Apply the Landlock ruleset.
///
/// Returns the filesystem status and Landlock's contribution to the network
/// status, which only covers [`NetPolicy::Outbound`]. The caller combines it
/// with the seccomp result.
fn apply_landlock(
    policy: &Policy,
    reads: &[std::path::PathBuf],
    writes: &[std::path::PathBuf],
) -> Result<(LayerStatus, LayerStatus), SandboxError> {
    let abi = VETTED_ABI;

    // Landlock can restrict binding but not connecting-in-general, so it covers
    // `Outbound`. `Deny` is enforced by seccomp instead, because
    // it must also cover UDP and raw sockets.
    let restrict_bind = restricts_bind(policy.net_policy());

    let status: RestrictionStatus = (|| -> Result<RestrictionStatus, landlock::RulesetError> {
        let mut ruleset = Ruleset::default().set_compatibility(CompatLevel::BestEffort);
        ruleset = ruleset.handle_access(AccessFs::from_all(abi))?;
        if restrict_bind {
            ruleset = ruleset.handle_access(AccessNet::BindTcp)?;
        }
        // Deny signalling and abstract-socket connections to processes outside
        // this domain (ABI 6+). Downgrades to a no-op on older kernels.
        // Nested native-behind-workerd guests therefore cannot use a parent
        // `abstract:` SOCKET_PROXY; the launcher advertises a pathname under
        // `/proc/self/fd/{inherited dir fd}/` instead (see bookclerk-workerd
        // `unix_bind::bind_socket_proxy`).
        ruleset = ruleset.scope(Scope::from_all(abi))?;

        let mut created = ruleset.create()?;
        created = created.add_rules(path_beneath_rules(reads, AccessFs::from_read(abi)))?;
        created = created.add_rules(path_beneath_rules(writes, AccessFs::from_all(abi)))?;
        // `BindTcp` is handled above but no port rule is ever added, so an
        // `Outbound` process is refused every bind.
        created.restrict_self()
    })()
    .map_err(|err| SandboxError::backend(policy.label(), err))?;

    let filesystem = match status.ruleset {
        RulesetStatus::FullyEnforced => LayerStatus::Enforced,
        RulesetStatus::PartiallyEnforced => LayerStatus::Partial(format!(
            "kernel landlock ABI below v{}; some access rights unhandled",
            abi as i32
        )),
        // The bug PR #61 shipped: treating this as success left the process
        // completely unconfined while reporting a jail.
        RulesetStatus::NotEnforced => LayerStatus::Unsupported(
            "kernel has no usable Landlock support; no filesystem allowlist applied".to_string(),
        ),
    };

    let network = match (policy.net_policy(), &filesystem) {
        (NetPolicy::Full | NetPolicy::Deny | NetPolicy::LocalIpc, _) => LayerStatus::NotRequested,
        (NetPolicy::Outbound, LayerStatus::Enforced) => LayerStatus::Enforced,
        (NetPolicy::Outbound, _) => LayerStatus::Unsupported(
            "landlock could not restrict TCP bind; inbound listeners are not blocked".to_string(),
        ),
    };

    Ok((filesystem, network))
}

/// Syscalls no Bookclerk component has any business making. Denied with
/// `EPERM` rather than killing the process, so a library probing for a feature
/// degrades instead of crashing.
fn denied_syscalls() -> Vec<i64> {
    let mut denied = vec![
        libc::SYS_ptrace,
        libc::SYS_process_vm_readv,
        libc::SYS_process_vm_writev,
        libc::SYS_kexec_load,
        libc::SYS_init_module,
        libc::SYS_finit_module,
        libc::SYS_delete_module,
        libc::SYS_mount,
        libc::SYS_umount2,
        libc::SYS_pivot_root,
        libc::SYS_chroot,
        libc::SYS_reboot,
        libc::SYS_swapon,
        libc::SYS_swapoff,
        libc::SYS_bpf,
        libc::SYS_perf_event_open,
        libc::SYS_userfaultfd,
        libc::SYS_keyctl,
        libc::SYS_add_key,
        libc::SYS_request_key,
        libc::SYS_open_by_handle_at,
        libc::SYS_setns,
        libc::SYS_unshare,
        libc::SYS_acct,
        libc::SYS_settimeofday,
        libc::SYS_clock_settime,
        libc::SYS_syslog,
        libc::SYS_setuid,
        libc::SYS_setgid,
        libc::SYS_setreuid,
        libc::SYS_setregid,
        libc::SYS_setresuid,
        libc::SYS_setresgid,
    ];
    #[cfg(target_arch = "x86_64")]
    {
        denied.push(libc::SYS_kexec_file_load);
        denied.push(libc::SYS_ioperm);
        denied.push(libc::SYS_iopl);
        denied.push(libc::SYS_modify_ldt);
    }
    denied
}

/// Installs a seccomp-bpf filter denying privileged syscalls and, when asked, IP sockets.
fn apply_seccomp(policy: &Policy) -> Result<LayerStatus, SandboxError> {
    let arch: TargetArch = std::env::consts::ARCH.try_into().map_err(|_| {
        SandboxError::backend(policy.label(), "unsupported architecture for seccomp")
    })?;

    let mut rules: Vec<(i64, Vec<SeccompRule>)> = denied_syscalls()
        .into_iter()
        .map(|nr| (nr, vec![]))
        .collect();

    // `NetPolicy::Deny` means no IP sockets of any kind. Filtering `socket` by
    // address family also covers UDP and raw, which Landlock's TCP-only network
    // rules cannot reach.
    // `LocalIpc` is the same on Linux: a workerd jail talks only over Unix
    // sockets.
    if matches!(policy.net_policy(), NetPolicy::Deny | NetPolicy::LocalIpc) {
        let mut socket_rules = Vec::new();
        for family in [libc::AF_INET, libc::AF_INET6, libc::AF_PACKET] {
            let condition =
                SeccompCondition::new(0, SeccompCmpArgLen::Dword, SeccompCmpOp::Eq, family as u64)
                    .map_err(|err| SandboxError::backend(policy.label(), err))?;
            socket_rules.push(
                SeccompRule::new(vec![condition])
                    .map_err(|err| SandboxError::backend(policy.label(), err))?,
            );
        }
        rules.push((libc::SYS_socket, socket_rules));
    }

    if !policy.exec_allowed() {
        rules.push((libc::SYS_execve, vec![]));
        rules.push((libc::SYS_execveat, vec![]));
        rules.extend(new_process_rules(policy)?);
    }

    // Landlock's `restrict_self` already sets it, but seccomp must not depend
    // on Landlock having succeeded.
    let rc = unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) };
    if rc != 0 {
        return Err(SandboxError::backend(
            policy.label(),
            format!(
                "PR_SET_NO_NEW_PRIVS failed: {}",
                std::io::Error::last_os_error()
            ),
        ));
    }

    install_filter(policy, arch, rules, libc::EPERM)?;
    if !policy.exec_allowed() {
        // `clone3` takes its flags in memory, where a filter cannot read
        // them. Reported as missing, it makes the C library start threads
        // with `clone`, whose flags the rules above do read.
        install_filter(policy, arch, vec![(libc::SYS_clone3, vec![])], libc::ENOSYS)?;
    }

    Ok(LayerStatus::Enforced)
}

/// Rules that refuse every way to start a process but `clone3`, and let
/// threads start.
///
/// Killing a confined process then ends all of it: a child could leave its
/// process group and outlive it.
///
/// # Errors
///
/// Returns [`SandboxError`] when a rule cannot be built.
fn new_process_rules(policy: &Policy) -> Result<Vec<(i64, Vec<SeccompRule>)>, SandboxError> {
    let thread = libc::CLONE_THREAD as u64;
    let not_a_thread = SeccompCondition::new(
        0,
        SeccompCmpArgLen::Dword,
        SeccompCmpOp::MaskedEq(thread),
        0,
    )
    .and_then(|condition| SeccompRule::new(vec![condition]))
    .map_err(|err| SandboxError::backend(policy.label(), err))?;
    #[cfg_attr(not(target_arch = "x86_64"), allow(unused_mut))]
    let mut rules = vec![(libc::SYS_clone, vec![not_a_thread])];
    // Other architectures only have `clone`.
    #[cfg(target_arch = "x86_64")]
    rules.extend([(libc::SYS_fork, vec![]), (libc::SYS_vfork, vec![])]);
    Ok(rules)
}

/// Installs one seccomp filter that answers each of `rules` with `errno` and
/// allows everything else.
///
/// This is a deny list, not an allow list: the filesystem allowlist is the
/// primary boundary, and an allow list over tokio plus three codec libraries
/// would break on every dependency bump.
///
/// # Errors
///
/// Returns [`SandboxError`] when the filter cannot be built or installed.
fn install_filter(
    policy: &Policy,
    arch: TargetArch,
    rules: Vec<(i64, Vec<SeccompRule>)>,
    errno: i32,
) -> Result<(), SandboxError> {
    let filter = SeccompFilter::new(
        rules.into_iter().collect(),
        SeccompAction::Allow,
        SeccompAction::Errno(errno.unsigned_abs()),
        arch,
    )
    .map_err(|err| SandboxError::backend(policy.label(), err))?;
    let program: BpfProgram = filter
        .try_into()
        .map_err(|err| SandboxError::backend(policy.label(), format!("{err:?}")))?;
    seccompiler::apply_filter(&program).map_err(|err| SandboxError::backend(policy.label(), err))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abi_probe_reports_a_definite_answer() {
        // Either the syscall exists and returns a version, or it does not.
        // Both are fine; a panic or a hang is not.
        match probe_abi() {
            Ok(abi) => assert!(abi >= 0),
            Err(errno) => assert!(errno != 0),
        }
    }

    #[test]
    fn capabilities_detail_mentions_landlock() {
        let caps = capabilities();
        assert_eq!(caps.backend, BACKEND);
        assert!(caps.detail.contains("landlock"), "detail: {}", caps.detail);
        assert!(caps.syscall, "seccomp should always be reported available");
    }

    /// openSUSE/SLE symlink the CA bundle under `/etc/ssl` into this directory;
    /// Landlock checks the target, so HTTPS guests need an explicit grant.
    #[test]
    fn system_reads_include_var_lib_ca_certificates() {
        let paths = system_read_paths();
        assert!(
            paths.contains(&"/var/lib/ca-certificates"),
            "missing /var/lib/ca-certificates in {paths:?}"
        );
    }

    /// `Deny` is enforced by seccomp, not Landlock, and used to be reported as
    /// "not requested" — which reads like the restriction never engaged. The
    /// media worker runs with `Deny`, so that is the line operators see most.
    #[test]
    fn deny_reports_as_enforced_even_though_landlock_did_not_do_it() {
        assert_eq!(
            combine_network_status(NetPolicy::Deny, LayerStatus::NotRequested),
            LayerStatus::Enforced
        );
    }

    #[test]
    fn outbound_reports_what_landlock_managed() {
        assert_eq!(
            combine_network_status(NetPolicy::Outbound, LayerStatus::Enforced),
            LayerStatus::Enforced
        );
        let unsupported = LayerStatus::Unsupported("no bind restriction".into());
        assert_eq!(
            combine_network_status(NetPolicy::Outbound, unsupported.clone()),
            unsupported
        );
    }

    #[test]
    fn only_the_outbound_policy_restricts_bind() {
        assert!(restricts_bind(NetPolicy::Outbound));
        assert!(!restricts_bind(NetPolicy::LocalIpc));
        assert!(!restricts_bind(NetPolicy::Deny));
        assert!(!restricts_bind(NetPolicy::Full));
    }

    #[test]
    fn full_network_is_not_a_restriction() {
        assert_eq!(
            combine_network_status(NetPolicy::Full, LayerStatus::NotRequested),
            LayerStatus::NotRequested
        );
    }

    #[test]
    fn deny_list_covers_ptrace_and_module_loading() {
        let denied = denied_syscalls();
        assert!(denied.contains(&libc::SYS_ptrace));
        assert!(denied.contains(&libc::SYS_init_module));
        assert!(denied.contains(&libc::SYS_setuid));
    }

    #[test]
    fn cgroup_limit_files_use_expected_wire_format() {
        let dir = tempfile::tempdir().expect("tempdir");
        let limits = crate::ResourceLimits {
            memory_bytes: Some(512 * 1024 * 1024),
            cpu_rate_percent: Some(80),
            active_processes: Some(8),
        };
        write_cgroup_limits(dir.path(), &limits).expect("write");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("memory.max")).unwrap(),
            (512 * 1024 * 1024).to_string()
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("cpu.max")).unwrap(),
            "80000 100000"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("pids.max")).unwrap(),
            "8"
        );
    }

    #[test]
    fn joining_a_session_cgroup_does_not_rewrite_limits() {
        let dir = tempfile::tempdir().expect("tempdir");
        let limits = crate::ResourceLimits {
            memory_bytes: Some(64 * 1024 * 1024),
            cpu_rate_percent: Some(25),
            active_processes: Some(3),
        };
        // A missing join target fails closed.
        let missing = dir.path().join("nope");
        let err = try_apply_cgroup_v2(&limits, Some(&missing)).expect_err("missing");
        assert!(err.contains("not a directory"), "{err}");

        // A present leaf is joined by writing cgroup.procs only — never
        // memory.max / cpu.max / pids.max (those stay host-owned).
        try_apply_cgroup_v2(&limits, Some(dir.path())).expect("join temp leaf");
        assert!(
            !dir.path().join("memory.max").exists(),
            "join must not rewrite host-owned limits"
        );
        assert!(!dir.path().join("cpu.max").exists());
        assert!(!dir.path().join("pids.max").exists());
        let procs = std::fs::read_to_string(dir.path().join("cgroup.procs")).expect("procs");
        assert_eq!(procs, std::process::id().to_string());
    }

    /// Real delegated hierarchy only. A temp file named `cgroup.procs` is not
    /// this test: uniqueness is `create_dir` failing with `AlreadyExists`.
    #[test]
    fn exclusive_session_leaves_when_the_hierarchy_is_delegated() {
        let limits = crate::ResourceLimits {
            memory_bytes: None,
            cpu_rate_percent: None,
            active_processes: Some(32),
        };
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let suffix = format!("excl-{}-{nonce}", std::process::id());
        let first = match create_session_cgroup(&limits, &suffix) {
            Ok(dir) => dir,
            Err(err) => {
                eprintln!(
                    "delegated cgroup unavailable ({err}); exclusive leaf enforcement was not asserted. \
                     process-group kill is the fallback and does not cover a descendant that calls setsid"
                );
                return;
            }
        };
        let err = create_session_cgroup(&limits, &suffix)
            .expect_err("a second session must not share the leaf");
        assert!(
            err.contains("already exists"),
            "collision must name the existing leaf: {err}"
        );
        let second =
            create_session_cgroup(&limits, &format!("{suffix}-b")).expect("distinct suffix");
        assert_ne!(
            first, second,
            "two sessions of one plugin need distinct leaves"
        );
        destroy_session_cgroup(&first).expect("remove first");
        destroy_session_cgroup(&second).expect("remove second");
        assert!(!first.exists());
        assert!(!second.exists());
        destroy_session_cgroup(&first).expect("idempotent destroy");
    }

    /// A directory that is not a cgroup has neither kill mechanism.
    #[test]
    fn destroy_without_cgroup_kill_names_the_missing_mechanism() {
        let dir = tempfile::tempdir().expect("tempdir");
        let err = destroy_session_cgroup(dir.path()).expect_err("not a cgroup");
        assert!(
            err.contains("cgroup.kill") && err.contains("unsupported"),
            "the error must name cgroup.kill and unsupported: {err}"
        );
    }

    /// A fake membership list is not a reason to signal the pid it names.
    #[test]
    fn destroy_without_cgroup_kill_leaves_a_listed_pid_alive() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("sleep");
        std::fs::write(dir.path().join("cgroup.procs"), child.id().to_string()).expect("procs");
        let err = destroy_session_cgroup(dir.path()).expect_err("not a cgroup");
        assert!(
            err.contains("cgroup.kill") && err.contains("unsupported"),
            "the error must name cgroup.kill and unsupported: {err}"
        );
        assert!(
            child.try_wait().expect("status").is_none(),
            "destroy signalled pid {} from cgroup.procs",
            child.id()
        );
        let _ = child.kill();
        let _ = child.wait();
    }

    /// `cgroup.kill` during fork churn removes that leaf and leaves another session up.
    ///
    /// A missing delegated hierarchy is recorded and is not an enforcement pass.
    /// `BOOKCLERK_CGROUP_ENFORCEMENT=required` panics instead of skipping.
    #[test]
    fn cgroup_kill_during_fork_churn_spares_the_other_session() {
        let limits = crate::ResourceLimits {
            memory_bytes: None,
            cpu_rate_percent: None,
            active_processes: Some(16),
        };
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let churn_dir = match create_session_cgroup(&limits, &format!("churn-{nonce}")) {
            Ok(dir) => dir,
            Err(err) => {
                skip_delegated_cgroup(&format!(
                    "delegated cgroup unavailable ({err}); cgroup.kill enforcement was not asserted. \
                     process-group kill is the fallback and does not cover a descendant that calls setsid"
                ));
                return;
            }
        };
        let other = match create_session_cgroup(&limits, &format!("churn-{nonce}-other")) {
            Ok(dir) => dir,
            Err(err) => {
                let _ = destroy_session_cgroup(&churn_dir);
                panic!("second session leaf failed after the first was created: {err}");
            }
        };
        let mut churn = spawn_cgroup_member(&churn_dir, "churn");
        let mut sleeper = spawn_cgroup_member(&other, "sleep");
        std::thread::sleep(std::time::Duration::from_millis(50));
        destroy_session_cgroup(&churn_dir).expect("cgroup.kill removes the churn leaf");
        assert!(
            !churn_dir.exists(),
            "churn leaf {} remains",
            churn_dir.display()
        );
        let churn_status = churn.try_wait().expect("churn status");
        assert!(
            churn_status.is_some(),
            "fork-churn leader {} still running after cgroup.kill",
            churn.id()
        );
        assert!(
            other.exists(),
            "the other session leaf was removed with the churn leaf"
        );
        assert!(
            sleeper.try_wait().expect("sleeper status").is_none(),
            "the other session's process died during churn teardown"
        );
        destroy_session_cgroup(&other).expect("remove the other session");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while sleeper.try_wait().expect("sleeper status").is_none()
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(
            sleeper.try_wait().expect("sleeper status").is_some(),
            "the other session's process survived its own cgroup.kill"
        );
        assert!(!other.exists(), "other session leaf remains");
        eprintln!(
            "cgroup.kill enforcement was enforced; fork churn died and the other session stayed alive until its own teardown"
        );
    }

    /// Restrictive parent, populated host child, and a session leaf under that parent.
    ///
    /// The fixture is a child of the current cgroup's parent when that parent
    /// already delegates `pids`. Product placement does not look at that
    /// ancestor. A cgroup that cannot be delegated skips with a line that says
    /// enforcement was not asserted. `BOOKCLERK_CGROUP_ENFORCEMENT=required`
    /// panics instead of skipping.
    #[test]
    fn owned_subtree_session_leaf_stays_under_the_restrictive_parent() {
        if std::env::var_os("BOOKCLERK_CGROUP_HELPER").is_some() {
            cgroup_placement_helper();
            return;
        }
        let Some(restrictive) = try_restrictive_parent("session leaf") else {
            return;
        };
        let _cleanup = RemoveCgroupTree(restrictive.clone());
        let report = std::env::temp_dir().join(format!(
            "bookclerk-cgroup-report-{}-place",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&report);
        let mut helper = spawn_cgroup_helper(&restrictive, &report, "place");
        let text = wait_report(&report);
        let leaf = report_field(&text, "leaf");
        let sleeper: u32 = report_field(&text, "sleeper").parse().expect("sleeper pid");
        let leaf = std::path::PathBuf::from(leaf);
        assert_eq!(
            leaf.parent(),
            Some(restrictive.as_path()),
            "session leaf escaped the restrictive cgroup: {}",
            leaf.display()
        );
        assert!(
            restrictive.join(HOST_CGROUP_NAME).is_dir(),
            "host child was not created beside the session leaf"
        );
        assert_eq!(
            std::fs::read_to_string(restrictive.join("pids.max"))
                .expect("pids.max")
                .trim(),
            "64",
            "creating the leaf rewrote the parent limit"
        );
        let cgroup = std::fs::read_to_string(format!("/proc/{sleeper}/cgroup")).unwrap_or_default();
        assert!(
            cgroup.contains(restrictive.file_name().unwrap().to_str().unwrap()),
            "session process is not under the restrictive parent: {cgroup}"
        );
        assert!(
            process_alive(sleeper),
            "session process died before teardown"
        );
        std::fs::write(restrictive.join("cgroup.kill"), "1").expect("parent cgroup.kill");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while process_alive(sleeper) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(
            !process_alive(sleeper),
            "parent cgroup.kill left session pid {sleeper} alive"
        );
        let _ = helper.wait();
        eprintln!(
            "session cgroup subtree enforcement was enforced; parent cgroup.kill stopped pid {sleeper}"
        );
    }

    /// A pid that is not a descendant stays in the parent, and nothing is created outside it.
    #[test]
    fn foreign_pid_in_the_parent_refuses_the_session_leaf() {
        if std::env::var_os("BOOKCLERK_CGROUP_HELPER").is_some() {
            cgroup_placement_helper();
            return;
        }
        let Some(restrictive) = try_restrictive_parent("foreign pid") else {
            return;
        };
        let _cleanup = RemoveCgroupTree(restrictive.clone());
        let owner = restrictive
            .parent()
            .expect("restrictive parent")
            .to_path_buf();
        let outside_before = cgroup_child_names(&owner);
        let mut foreign = spawn_cgroup_member(&restrictive, "sleep");
        let foreign_pid = foreign.id();
        let report = std::env::temp_dir().join(format!(
            "bookclerk-cgroup-report-{}-foreign",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&report);
        let mut helper = spawn_cgroup_helper(&restrictive, &report, "foreign");
        let text = wait_report(&report);
        assert!(
            text.contains("refused"),
            "foreign pid did not refuse session placement: {text}"
        );
        assert!(
            process_alive(foreign_pid),
            "foreign pid {foreign_pid} died when placement was refused"
        );
        assert!(
            !restrictive.join(HOST_CGROUP_NAME).exists(),
            "refused placement left {}",
            restrictive.join(HOST_CGROUP_NAME).display()
        );
        let outside_after = cgroup_child_names(&owner);
        let extra: Vec<_> = outside_after
            .iter()
            .filter(|name| {
                !outside_before.contains(name) && *name != restrictive.file_name().unwrap()
            })
            .cloned()
            .collect();
        assert!(
            extra.is_empty(),
            "placement created cgroups outside the restrictive parent: {extra:?}"
        );
        let _ = helper.wait();
        let _ = foreign.kill();
        let _ = foreign.wait();
        eprintln!(
            "session cgroup subtree enforcement was enforced; foreign pid {foreign_pid} stayed alive and placement was refused"
        );
    }

    /// `BOOKCLERK_CGROUP_ENFORCEMENT=required` turns a missing hierarchy into a
    /// failure. Unset, the same condition stays an explicit skip.
    fn cgroup_enforcement_required() -> bool {
        std::env::var("BOOKCLERK_CGROUP_ENFORCEMENT")
            .ok()
            .as_deref()
            == Some("required")
    }

    /// Records a missing delegated hierarchy. Panics when enforcement is required.
    fn skip_delegated_cgroup(message: &str) -> Option<std::path::PathBuf> {
        if cgroup_enforcement_required() {
            panic!("{message}");
        }
        eprintln!("{message}");
        None
    }

    fn try_restrictive_parent(label: &str) -> Option<std::path::PathBuf> {
        let current_rel = match current_cgroup_v2_path() {
            Ok(path) => path,
            Err(err) => {
                return skip_delegated_cgroup(&format!(
                    "{label}: delegated cgroup unavailable ({err}); enforcement was not asserted"
                ));
            }
        };
        let current = if current_rel.is_empty() || current_rel == "/" {
            Path::new("/sys/fs/cgroup").to_path_buf()
        } else {
            Path::new("/sys/fs/cgroup").join(current_rel.trim_start_matches('/'))
        };
        let Some(owner) = current.parent() else {
            return skip_delegated_cgroup(&format!(
                "{label}: delegated cgroup unavailable (no parent cgroup); enforcement was not asserted"
            ));
        };
        if !subtree_has_controller(owner, "pids") {
            return skip_delegated_cgroup(&format!(
                "{label}: delegated cgroup unavailable (parent does not delegate pids); enforcement was not asserted"
            ));
        }
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = owner.join(format!("bookclerk-test-restrictive-{nonce}"));
        if let Err(err) = std::fs::create_dir(&dir) {
            return skip_delegated_cgroup(&format!(
                "{label}: delegated cgroup unavailable ({err}); enforcement was not asserted"
            ));
        }
        let typ = std::fs::read_to_string(dir.join("cgroup.type")).unwrap_or_default();
        if typ.contains("invalid") || std::fs::write(dir.join("pids.max"), "64").is_err() {
            let _ = std::fs::remove_dir(&dir);
            return skip_delegated_cgroup(&format!(
                "{label}: delegated cgroup unavailable (child cannot take pids.max, type {typ}); enforcement was not asserted"
            ));
        }
        Some(dir)
    }

    fn spawn_cgroup_helper(restrictive: &Path, report: &Path, mode: &str) -> std::process::Child {
        let exe = std::env::current_exe().expect("test executable");
        std::process::Command::new(exe)
            .arg("platform::linux::tests::owned_subtree_session_leaf_stays_under_the_restrictive_parent")
            .arg("--exact")
            .env("BOOKCLERK_CGROUP_HELPER", mode)
            .env("BOOKCLERK_CGROUP_RESTRICTIVE", restrictive)
            .env("BOOKCLERK_CGROUP_REPORT", report)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("re-exec placement helper")
    }

    fn cgroup_placement_helper() {
        let restrictive = std::path::PathBuf::from(
            std::env::var("BOOKCLERK_CGROUP_RESTRICTIVE").expect("restrictive path"),
        );
        let report =
            std::path::PathBuf::from(std::env::var("BOOKCLERK_CGROUP_REPORT").expect("report"));
        let mode = std::env::var("BOOKCLERK_CGROUP_HELPER").unwrap_or_default();
        let write_report = |text: String| {
            let _ = std::fs::write(&report, text);
        };
        if let Err(err) = std::fs::write(
            restrictive.join("cgroup.procs"),
            std::process::id().to_string(),
        ) {
            write_report(format!("enter-failed {err}"));
            return;
        }
        let limits = crate::ResourceLimits {
            memory_bytes: None,
            cpu_rate_percent: None,
            active_processes: Some(32),
        };
        if mode == "foreign" {
            match create_session_cgroup(&limits, "foreign-probe") {
                Ok(dir) => write_report(format!("unexpected-ok {}", dir.display())),
                Err(err) => write_report(format!("refused {err}")),
            }
            return;
        }
        let leaf = match create_session_cgroup(&limits, "owned") {
            Ok(dir) => dir,
            Err(err) => {
                write_report(format!("create-failed {err}"));
                return;
            }
        };
        let mut sleeper = spawn_cgroup_member(&leaf, "sleep");
        write_report(format!(
            "leaf {}\nsleeper {}\n",
            leaf.display(),
            sleeper.id()
        ));
        let _ = sleeper.wait();
    }

    fn wait_report(path: &Path) -> String {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            if let Ok(text) = std::fs::read_to_string(path) {
                if !text.is_empty() {
                    return text;
                }
            }
            if std::time::Instant::now() >= deadline {
                panic!("placement helper wrote no report at {}", path.display());
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    fn report_field(text: &str, key: &str) -> String {
        text.lines()
            .find_map(|line| {
                line.strip_prefix(&format!("{key} "))
                    .map(str::trim)
                    .map(str::to_string)
            })
            .unwrap_or_else(|| panic!("report missing {key}: {text}"))
    }

    fn cgroup_child_names(dir: &Path) -> Vec<std::ffi::OsString> {
        let mut names = Vec::new();
        let Ok(entries) = std::fs::read_dir(dir) else {
            return names;
        };
        for entry in entries.flatten() {
            if entry.path().is_dir() {
                names.push(entry.file_name());
            }
        }
        names
    }

    fn process_alive(pid: u32) -> bool {
        std::path::Path::new(&format!("/proc/{pid}")).exists()
    }

    struct RemoveCgroupTree(std::path::PathBuf);

    impl Drop for RemoveCgroupTree {
        fn drop(&mut self) {
            remove_cgroup_tree(&self.0);
        }
    }

    fn remove_cgroup_tree(dir: &Path) {
        if !dir.exists() {
            return;
        }
        let _ = std::fs::write(dir.join("cgroup.kill"), "1");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while cgroup_populated(dir) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                if entry.path().is_dir() {
                    remove_cgroup_tree(&entry.path());
                }
            }
        }
        let _ = std::fs::remove_dir(dir);
    }

    /// Move a short-lived helper into `dir` and wait until it prints `ready`.
    fn spawn_cgroup_member(dir: &Path, mode: &str) -> std::process::Child {
        let script = r#"
import os, sys, time
leaf, mode = sys.argv[1], sys.argv[2]
with open(os.path.join(leaf, "cgroup.procs"), "w") as handle:
    handle.write(str(os.getpid()))
print("ready", flush=True)
if mode == "sleep":
    time.sleep(60)
    raise SystemExit(0)
end = time.time() + 30
while time.time() < end:
    try:
        pid = os.fork()
    except OSError:
        continue
    if pid == 0:
        time.sleep(60)
        os._exit(0)
"#;
        let mut child = std::process::Command::new("python3")
            .arg("-c")
            .arg(script)
            .arg(dir)
            .arg(mode)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("python3");
        let stdout = child.stdout.take().expect("stdout");
        let mut line = String::new();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(stdout), &mut line)
            .expect("ready");
        assert!(
            line.contains("ready"),
            "helper in {} did not join the cgroup: {line}",
            dir.display()
        );
        child
    }

    #[test]
    fn resource_limits_absent_report_not_requested() {
        assert_eq!(
            apply_cgroup_v2_limits(&Policy::new("plugin:echo")),
            LayerStatus::NotRequested
        );
    }

    #[test]
    fn permission_denied_cgroup_write_is_rewritten() {
        let raw =
            "write /sys/fs/cgroup/user.slice/app.slice/memory.max: Permission denied (os error 13)";
        let friendly = friendly_cgroup_error(raw.into());
        assert!(cgroup_controllers_not_delegated(&friendly), "{friendly}");
        assert!(
            !friendly.contains("Permission denied"),
            "raw sysfs path must not leak into the jail summary: {friendly}"
        );
    }
}
