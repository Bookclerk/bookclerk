//! Shared jailed-child spawn for Cap'n Proto `api_version = 3` stdio guests.

#![allow(clippy::missing_docs_in_private_items)]
#![cfg_attr(unix, allow(unsafe_code))] // `Command::pre_exec` + `inherit_fd_at` (dup2).

#[cfg(test)]
use std::collections::BTreeSet;
use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tracing::Instrument as _;

use bookclerk_config::Config;
#[cfg(unix)]
use bookclerk_sandbox::DuplexLink;
#[cfg(any(windows, test))]
use bookclerk_sandbox::GATEWAY_GUEST_RPC_WRITE_ENV;
#[cfg(test)]
use bookclerk_sandbox::GATEWAY_PROXY_ENV;
use bookclerk_sandbox::{
    join_capped_lines, push_capped_line, redact_capped, spawn_diag_stderr_enabled, truncate_utf8,
    with_fd_spawn_lock, GATEWAY_GUEST_RPC_ENV, SOCKET_PROXY_ENV, SPAWN_DIAG_MAX_LINES,
    SPAWN_DIAG_RECORD_BYTES, SPAWN_DIAG_TOTAL_BYTES, WORKERD_STATE_DIR_ENV,
};
#[cfg(windows)]
use bookclerk_sandbox::{DuplexHalf, StdioEnds};
#[cfg(windows)]
use bookclerk_sandbox::{JailHandoff, JailHandoffExtra, JAIL_HANDOFF_ENV};
#[cfg(unix)]
use bookclerk_sandbox::{GATEWAY_RPC_FD, GUEST_PROXY_FD};
use serde_json::Value;
#[cfg(windows)]
use tokio::io::AsyncWriteExt;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};

use crate::consent::{inject_workerd_grant_env, spawn_config_for_grant, spawn_grant, PluginGrant};
use crate::discover::DiscoveredPlugin;
use crate::jail::{GuestJail, Start};
use crate::python_snapshot::SnapshotSlot as PythonSnapshotSlot;
use crate::spawn_plan::{SpawnPlan, WORKERD_BIN_ENV};
use crate::{PluginError, Result};

/// Set to `1` or `true` in the host process to give each proxy a channel tag.
///
/// The variable is not copied into the guest. The tag is written under the
/// gateway session directory as [`TEST_CHANNEL_TAG_FILE`] and answered only
/// by that session's proxy. Production leaves it unset.
pub const TEST_CHANNEL_IDENT_ENV: &str = "BOOKCLERK_TEST_CHANNEL_IDENT";

/// Session-directory file holding the tag when [`TEST_CHANNEL_IDENT_ENV`] is set.
pub const TEST_CHANNEL_TAG_FILE: &str = "channel-tag";

/// Host-process description of one extra endpoint to add to the guest handoff.
///
/// Unix: `fd:<n>` of a socket in this process. Windows:
/// `handle:<read>,handle:<write>` of the guest pipe ends in this process.
/// The variable is not copied into the guest. Production leaves it unset, so
/// the guest preserve list stays [`bookclerk_sandbox::GUEST_PROXY_FD`] only.
/// Setting it transfers the endpoint. It does not, by itself, publish the
/// candidate metadata the guest uses to observe that slot.
pub const TEST_INJECT_EXTRA_ENDPOINT_ENV: &str = "BOOKCLERK_TEST_INJECT_EXTRA_ENDPOINT";

/// Host-process request to publish candidate-endpoint observation metadata.
///
/// `1` or `true` names the fixed Unix slot, and on Windows the handles from
/// [`TEST_INJECT_EXTRA_ENDPOINT_ENV`]. A Windows `handle:<read>,handle:<write>`
/// value names that candidate without transferring it. The variable is not
/// copied into the guest. Unset means the guest reports `not-run`, which is
/// not proof the endpoint is absent.
pub const TEST_OBSERVE_EXTRA_ENDPOINT_ENV: &str = "BOOKCLERK_TEST_OBSERVE_EXTRA_ENDPOINT";

static SPAWN_DIAG: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
static SPAWN_DIAG_SEQ: AtomicU64 = AtomicU64::new(1);

/// Record one secret-free startup line.
///
/// The line is a `bookclerk::spawn` tracing event and a byte-capped ring
/// entry. Raw stderr is written only when [`spawn_diag_stderr_enabled`] is
/// set (`BOOKCLERK_SPAWN_DIAG=1|true|stderr`). Session challenges are stripped.
/// Plugin stderr is not stored here; the per-session tail is separate.
pub fn note_spawn_stage(message: &str) {
    let line = push_stage(message);
    emit_structured_stage(&line);
}

/// The part of a ring line after its `bookclerk-spawn: stage N: ` prefix.
///
/// The ring's sequence number counts every step of every spawn in the
/// process, so in a log line it read as a per-plugin stage ("stage 29" for a
/// plugin's first step). Log lines carry the step alone; their timestamps
/// order them, and the ring keeps the number for deadline dumps.
fn step_of(line: &str) -> &str {
    line.strip_prefix("bookclerk-spawn: stage ")
        .and_then(|rest| rest.split_once(": "))
        .map_or(line, |(_, step)| step)
}

/// Bounded startup log for the current process.
///
/// A deadline handler prints this before exiting. The snapshot is a second
/// capped copy of the ring, not a join of unbounded strings.
#[must_use]
pub fn recent_spawn_diagnostics() -> String {
    SPAWN_DIAG
        .lock()
        .map(|ring| join_capped_lines(&ring, SPAWN_DIAG_TOTAL_BYTES))
        .unwrap_or_default()
}

fn push_stage(message: &str) -> String {
    // Classify a token that crosses the cap before any of its bytes are stored.
    let message = redact_capped(message, SPAWN_DIAG_RECORD_BYTES);
    let seq = SPAWN_DIAG_SEQ.fetch_add(1, Ordering::Relaxed);
    let line = format!("bookclerk-spawn: stage {seq}: {message}");
    if let Ok(mut ring) = SPAWN_DIAG.lock() {
        push_capped_line(
            &mut ring,
            &line,
            SPAWN_DIAG_RECORD_BYTES,
            SPAWN_DIAG_TOTAL_BYTES,
            SPAWN_DIAG_MAX_LINES,
        );
    }
    line
}

fn emit_structured_stage(line: &str) {
    tracing::info!(target: "bookclerk::spawn", "{}", step_of(line));
    if spawn_diag_stderr_enabled() {
        eprintln!("{line}");
        let _ = std::io::Write::flush(&mut std::io::stderr());
    }
}

/// Jailed plugin child with stdio pipes (describe not yet called).
pub(crate) struct SpawnedStdio {
    /// Provenance-qualified PluginKey (canonical text).
    pub id: String,
    /// Manifest display alias (`plugin.toml` `id`).
    pub alias: String,
    /// Child the host speaks Cap'n Proto to (gateway / isolate / direct).
    pub child: Child,
    /// Native sibling when this session is native-behind-workerd.
    pub guest: Option<Child>,
    /// Guest stdin (host writes RPC / capnp) — the gateway / primary child.
    pub stdin: ChildStdin,
    /// Guest stdout (host reads RPC / capnp).
    pub stdout: ChildStdout,
    /// Covering **effective** grant (persisted ∩ overlays).
    pub grant: PluginGrant,
    /// Persisted operator grant before host overlays.
    pub persisted_grant: PluginGrant,
    /// The `NETWORK` binding every `open` of this session carries.
    pub network: bookclerk_plugin_abi::NetworkGrant,
    /// Spawn config JSON or destination context extras.
    pub spawn_config: Value,
    /// Guest HOME / data directory.
    pub data: PathBuf,
    /// Guest TMPDIR / scratch directory.
    pub scratch: PathBuf,
    /// Host-owned gateway session directory (removed when the vat drops).
    pub session_dir: Option<PathBuf>,
    /// Native-behind gateway pid (the Cap'n Proto child).
    pub gateway_pid: Option<u32>,
    /// Native guest pid, or the single child when there is no sibling.
    pub guest_pid: Option<u32>,
    /// AppContainer package SID of the native guest.
    #[cfg(windows)]
    pub package_sid: Option<String>,
    /// Host-owned AppContainer profile for the Cap'n Proto child.
    #[cfg(windows)]
    #[allow(dead_code)]
    pub appcontainer: Option<bookclerk_sandbox::spawn::AppContainerSession>,
    /// Host-owned AppContainer profile for the native sibling.
    #[cfg(windows)]
    #[allow(dead_code)]
    pub guest_appcontainer: Option<bookclerk_sandbox::spawn::AppContainerSession>,
    /// Windows session Job (`KILL_ON_JOB_CLOSE`) covering both jails.
    #[cfg(windows)]
    #[allow(dead_code)]
    pub session_job: Option<bookclerk_sandbox::SessionJob>,
    /// Best-effort spawn continued with no outer Job because that kernel
    /// feature is unsupported. Required isolation fails before this is set.
    #[cfg(windows)]
    #[allow(dead_code)] // recorded on the session; Required isolation never sets it
    pub outer_job_unsupported: bool,
    /// Cancel flag shared by the host proxy, initial describe, and RPCs.
    pub cancel: Arc<AtomicBool>,
    /// Host CONNECT proxy. Drop cancels its tasks.
    pub proxy: Option<bookclerk_workerd::socket_proxy::ProxyServer>,
    /// Pid and start time captured when each sibling was spawned.
    ///
    /// Cleanup signals that process group only while the start time still
    /// matches. The leader must still be a zombie: reaping it drops the start
    /// time, and a recycled pid is not signalled.
    pub identities: SiblingIdentities,
    /// Linux cgroup leaf. Drop kills members and removes the directory.
    #[cfg(target_os = "linux")]
    #[allow(dead_code)] // ownership is the Drop impl; nothing else reads the path
    pub session_cgroup: Option<crate::jail::SessionCgroup>,
    /// Guest pathname-socket directory. Drop removes it.
    #[cfg(unix)]
    #[allow(dead_code)] // ownership is the Drop impl; the session clones the path
    pub guest_ipc: Option<crate::jail::GuestIpcDir>,
    /// Host-owned ACL rollback for this session's package SIDs.
    #[cfg(windows)]
    #[allow(dead_code)] // Drop revokes; the vat owns the journal by holding it
    pub acl_journal: AclJournal,
    /// Last lines of guest + gateway stderr, for spawn failures.
    pub stderr_tail: Arc<Mutex<VecDeque<String>>>,
    /// The guest calls in flight, which file the process's stderr lines
    /// under the call that wrote them.
    pub(crate) calls: crate::call_scope::CallScope,
    /// Files dir used to re-read `plugin-grants.json` before returning a session.
    pub files_dir: PathBuf,
}

/// Child processes plus the session cancel token, proxy, and recorded identities.
struct SpawnedParts {
    child: Child,
    guest: Option<Child>,
    stdin: ChildStdin,
    stdout: ChildStdout,
    gateway_pid: Option<u32>,
    guest_pid: Option<u32>,
    session_job: Option<WindowsSessionJob>,
    cancel: Arc<AtomicBool>,
    proxy: Option<bookclerk_workerd::socket_proxy::ProxyServer>,
    identities: SiblingIdentities,
}

/// Removes `session_dir` unless [`Self::disarm`] is called after a successful spawn.
struct SessionDirGuard(Option<PathBuf>);

impl SessionDirGuard {
    #[cfg(windows)]
    fn path(&self) -> Option<&std::path::Path> {
        self.0.as_deref()
    }

    fn disarm(&mut self) -> Option<PathBuf> {
        self.0.take()
    }
}

impl Drop for SessionDirGuard {
    fn drop(&mut self) {
        // Still armed only when revoke returned Ok (or never started). A failed
        // revoke disarms this guard so the session directory stays. A leftover
        // journal file after a successful revoke does not keep the directory:
        // that matches `VatHostCleanup`, which keys off `revoke_ok`.
        if let Some(dir) = self.0.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// Spawns the jailed guest with piped stdio. Caller performs Cap'n Proto connect.
///
/// `plan` names the program the jail execs (`bookclerk-workerd` on the product
/// path) and, for a native backend, the sibling the host starts beside it.
///
/// # Errors
///
/// Fails when no covering grant exists, the jail cannot be applied, or the
/// process cannot be started.
pub(crate) async fn spawn_stdio_guest(
    plugin: &DiscoveredPlugin,
    plan: &SpawnPlan,
    config: &Config,
    config_table: Value,
    extra_env: &[(&str, OsString)],
    local_output_root: Option<&std::path::Path>,
) -> Result<SpawnedStdio> {
    if let Some(message) = plugin.manifest.unimplemented_surface() {
        return Err(PluginError::message(message));
    }
    let id = plugin.plugin_key().canonical().to_string();
    note_spawn_stage(&format!("spawn begin plugin={id}"));
    tokio::task::yield_now().await;
    let alias = plugin.manifest.id.clone();
    let persisted_grant = spawn_grant(&config.paths().files_dir, plugin)?;
    let spawn_config = spawn_config_for_grant(&persisted_grant, config_table);
    let mut grant = effective_spawn_grant(&persisted_grant, plugin, config);
    // Network settings reach the policy only once their destination is
    // approved; the guest sees the same values in `CONFIG`.
    let setting_statuses = crate::setting_grants::apply_setting_destinations(
        &mut grant,
        &plugin.manifest,
        &spawn_config,
    );
    let network = crate::setting_grants::network_grant_binding(&grant, &setting_statuses);
    // Unix takes the cgroup and guest IPC directory out of the jail. Windows
    // only moves fields, so `mut` is unused there.
    #[cfg_attr(windows, allow(unused_mut))]
    let mut jail = GuestJail::plan_with_local_root(
        config,
        plugin,
        plan,
        local_output_root,
        extra_env
            .iter()
            .any(|(key, _)| *key == bookclerk_plugin_abi::SQLITE_PREVIEW_PATH_ENV),
    )?;
    // A Python isolate starts from its stored snapshot, or saves one.
    let snapshot = python_snapshot_slot(config, plugin, plan, &mut jail);
    let mut snapshot_env: Vec<(&str, OsString)> = extra_env.to_vec();
    if let Some(slot) = &snapshot {
        snapshot_env.extend(slot.env());
    }
    let extra_env = snapshot_env.as_slice();
    note_spawn_stage(&format!("spawn planned plugin={id}"));
    let mut session_guard = SessionDirGuard(jail.session_dir.clone());
    let stderr_tail = Arc::new(Mutex::new(VecDeque::new()));
    let calls = crate::call_scope::CallScope::default();
    #[cfg(windows)]
    let mut acl_journal = build_acl_journal(&jail, plan);
    // The journal must be on disk before the jail grants ACEs. It lives in
    // `acl-journals/` beside the session directory, which the gateway cannot
    // write. A later revoke can fail, and the rewrite of the unrevoked suffix
    // can fail too. The pre-grant file is what the next session plan retries.
    // The owner lock is taken first so that sweep does not treat this live
    // session as abandoned.
    #[cfg(windows)]
    if let Some(dir) = acl_journal.persist_dir.clone() {
        if !acl_journal.entries.is_empty() {
            acl_journal.owner = Some(JournalOwnerLock::acquire(&dir)?);
            persist_planned_acl_journal(&dir, &acl_journal.entries)?;
        }
    }

    let spawned = if jail.guest_start.is_some() {
        spawn_siblings(
            plugin,
            plan,
            &jail,
            &grant,
            extra_env,
            &id,
            Arc::clone(&stderr_tail),
            calls.clone(),
        )
        .await
    } else {
        spawn_single(
            plugin,
            plan,
            &jail,
            &grant,
            extra_env,
            &id,
            Arc::clone(&stderr_tail),
            calls.clone(),
        )
        .await
    };

    if let Some(slot) = snapshot {
        // Promotes a snapshot this start saved, and removes the staging
        // directory either way.
        slot.promote_when_ready();
    }

    let parts = match spawned {
        Ok(parts) => parts,
        Err(err) => {
            #[cfg(windows)]
            {
                let failed = if let Some(dir) = session_guard.path() {
                    let mut entries = acl_journal.take_entries();
                    let failed = revoke_journal_for_session(&mut entries, dir).is_err();
                    if !entries.is_empty() {
                        acl_journal.restore_entries(entries);
                    }
                    failed
                } else {
                    false
                };
                if failed {
                    let _kept = session_guard.disarm();
                }
            }
            return Err(err);
        }
    };
    let session_dir = session_guard.disarm();
    #[cfg(not(windows))]
    let _ = &parts.session_job;
    #[cfg(windows)]
    let outer_job_unsupported = jail.guest_start.is_some() && parts.session_job.is_none();
    #[cfg(target_os = "linux")]
    let session_cgroup = jail.session_cgroup.take();
    #[cfg(unix)]
    let guest_ipc = jail.guest_ipc.take();

    Ok(SpawnedStdio {
        id,
        alias,
        child: parts.child,
        guest: parts.guest,
        stdin: parts.stdin,
        stdout: parts.stdout,
        grant,
        persisted_grant,
        network,
        spawn_config,
        data: jail.data,
        scratch: jail.scratch,
        session_dir,
        gateway_pid: parts.gateway_pid,
        guest_pid: parts.guest_pid,
        #[cfg(windows)]
        package_sid: jail.package_sid,
        #[cfg(windows)]
        appcontainer: jail.appcontainer,
        #[cfg(windows)]
        guest_appcontainer: jail.guest_appcontainer,
        #[cfg(windows)]
        session_job: parts.session_job,
        #[cfg(windows)]
        outer_job_unsupported,
        cancel: parts.cancel,
        proxy: parts.proxy,
        identities: parts.identities,
        #[cfg(target_os = "linux")]
        session_cgroup,
        #[cfg(unix)]
        guest_ipc,
        #[cfg(windows)]
        acl_journal,
        stderr_tail,
        calls,
        files_dir: config.paths().files_dir.clone(),
    })
}

/// Plans the Python snapshot for a workerd isolate and lets its jail read
/// the stored snapshot and write the staging directory.
///
/// # Returns
///
/// `None` when the guest is not a Python isolate or no snapshot can be
/// planned; the guest then starts without one.
fn python_snapshot_slot(
    config: &Config,
    plugin: &DiscoveredPlugin,
    plan: &SpawnPlan,
    jail: &mut GuestJail,
) -> Option<PythonSnapshotSlot> {
    if plan.runtime != crate::GuestRuntimeKind::Workerd {
        return None;
    }
    let state_root = crate::jail::plugin_state_root(config, plugin).ok()?;
    let slot = PythonSnapshotSlot::plan(&state_root, plugin)?;
    if let Start::Confined { spec, .. } = &mut jail.start {
        slot.grant(&mut spec.reads, &mut spec.writes);
    }
    Some(slot)
}

/// Single-child spawn (workerd isolate or diagnostic direct native).
#[allow(clippy::too_many_arguments, unused_variables)]
async fn spawn_single(
    plugin: &DiscoveredPlugin,
    plan: &SpawnPlan,
    jail: &GuestJail,
    grant: &PluginGrant,
    extra_env: &[(&str, OsString)],
    id: &str,
    stderr_tail: Arc<Mutex<VecDeque<String>>>,
    calls: crate::call_scope::CallScope,
) -> Result<SpawnedParts> {
    tracing::debug!(
        plugin = %id,
        program = %plan.launcher.display(),
        runtime = plan.runtime.label(),
        "starting plugin guest"
    );
    let mut cmd = command_for_start(&jail.start, &plan.launcher, &plan.args);
    apply_common_env(&mut cmd, plugin, id);
    if plan.fronted_by_workerd() {
        inject_workerd_grant_env(&mut cmd, grant);
        if let Some(workerd_bin) = &plan.workerd_bin {
            cmd.env(WORKERD_BIN_ENV, workerd_bin);
        }
    }
    apply_temp_and_home(&mut cmd, &jail.scratch, &jail.data);
    for (key, value) in extra_env {
        cmd.env(*key, value);
    }
    apply_spec_env(&mut cmd, &jail.start)?;
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    // A workerd launcher's jail has no IP reach (`NetPolicy::LocalIpc`): its
    // isolate's fetches and its broker's sockets leave as tunnels over this
    // link, and the host checks each one against the grant and dials it.
    let cancel = Arc::new(AtomicBool::new(false));
    let egress = if plan.fronted_by_workerd() {
        WorkerdEgress::prepare(&mut cmd, &jail.start, grant, &cancel)?
    } else {
        None
    };

    let mut child = with_fd_spawn_lock(|| cmd.spawn())?;
    let (proxy, egress_handoff) = match egress {
        Some(egress) => {
            let (proxy, handoff) = egress.started();
            (Some(proxy), handoff)
        }
        None => (None, None),
    };
    #[cfg(windows)]
    if let Some(handoff) = egress_handoff {
        if let Err(err) = handoff.write(&mut child).await {
            let _ = child.kill().await;
            return Err(err);
        }
    }
    #[cfg(not(windows))]
    let _ = egress_handoff;
    let identities = sibling_identities(Some(&child), None);
    if let Some(stderr) = child.stderr.take() {
        forward_guest_stderr(
            id.to_string(),
            "guest",
            stderr,
            Arc::clone(&stderr_tail),
            calls.clone(),
        );
    }
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| PluginError::message("plugin stdin missing"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| PluginError::message("plugin stdout missing"))?;
    let pid = child.id();
    Ok(SpawnedParts {
        child,
        guest: None,
        stdin,
        stdout,
        gateway_pid: None,
        guest_pid: pid,
        session_job: None,
        cancel,
        proxy,
        identities,
    })
}

/// The host side of a workerd launcher's egress link, before the spawn.
///
/// [`Self::prepare`] serves the host's CONNECT proxy on one end under the
/// isolate tunnel rule ([`bookclerk_workerd::socket_proxy::LinkPolicy::isolate`])
/// and names the other end in the launcher's environment. The session
/// challenge travels in that environment too; the launcher writes it first
/// and removes it, so workerd never inherits it.
struct WorkerdEgress {
    /// The running host proxy. Dropping it cancels its tasks.
    proxy: bookclerk_workerd::socket_proxy::ProxyServer,
    /// The launcher's end, held until the launcher has its copy.
    #[cfg(unix)]
    launcher_end: DuplexLink,
    /// The launcher's read half (host → launcher).
    #[cfg(windows)]
    launcher_read: DuplexHalf,
    /// The launcher's write half (launcher → host).
    #[cfg(windows)]
    launcher_write: DuplexHalf,
    /// Whether `bookclerk-jail` fronts the launcher and takes a handoff line.
    #[cfg(windows)]
    confined: bool,
}

/// The Windows handoff line that gives a jailed launcher its egress pipes.
#[cfg(windows)]
struct WorkerdEgressHandoff {
    /// The launcher's read half (host → launcher).
    read: DuplexHalf,
    /// The launcher's write half (launcher → host).
    write: DuplexHalf,
    /// Whether a handoff line is written; an unjailed launcher inherited
    /// the halves at spawn instead.
    confined: bool,
}

#[cfg(windows)]
impl WorkerdEgressHandoff {
    /// Duplicates the halves into the jail and writes the handoff line.
    ///
    /// The line leaves stdin and stdout alone, so the launcher's stdio stays
    /// the host RPC link, like the sibling gateway's handoff.
    ///
    /// # Errors
    ///
    /// `DuplicateHandle` or the stdin write failed.
    async fn write(self, child: &mut Child) -> Result<()> {
        if !self.confined {
            return Ok(());
        }
        // Built before any await: a raw process handle held across `.await`
        // makes the future `!Send`.
        let handoff = {
            let target = process_handle(child)?;
            let read = bookclerk_sandbox::duplicate_handle_into(self.read.as_raw_handle(), target)
                .map_err(|err| {
                    PluginError::message(format!("DuplicateHandle workerd egress read: {err}"))
                })?;
            let write =
                bookclerk_sandbox::duplicate_handle_into(self.write.as_raw_handle(), target)
                    .map_err(|err| {
                        PluginError::message(format!("DuplicateHandle workerd egress write: {err}"))
                    })?;
            JailHandoff {
                v: JailHandoff::VERSION,
                stdin: None,
                stdout: None,
                extra: vec![
                    JailHandoffExtra::inherited(bookclerk_sandbox::WORKERD_EGRESS_ENV, read),
                    JailHandoffExtra::inherited(bookclerk_sandbox::WORKERD_EGRESS_WRITE_ENV, write),
                ],
            }
        };
        write_handoff_line(child, &handoff).await
    }
}

/// Unix stand-in: the link is inherited at spawn, so nothing is written.
#[cfg(not(windows))]
struct WorkerdEgressHandoff;

impl WorkerdEgress {
    /// Creates the link, starts the host proxy and prepares `cmd`.
    ///
    /// # Arguments
    ///
    /// * `cmd` - The launcher's command, before spawn.
    /// * `start` - How the launcher starts; on Windows a jailed launcher
    ///   takes its pipes in a handoff line, an unjailed one inherits them.
    /// * `grant` - The effective grant; its egress policy is the tunnel rule.
    /// * `cancel` - The session fence; a revoke stops the proxy.
    ///
    /// # Returns
    ///
    /// `None` when the grant denies the network: the launcher then gets no
    /// link and its isolate's egress is `blocked`.
    ///
    /// # Errors
    ///
    /// The link or proxy could not be created.
    fn prepare(
        cmd: &mut Command,
        start: &Start,
        grant: &PluginGrant,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Option<Self>> {
        let policy = grant.egress_policy();
        if policy.mode == bookclerk_plugin_manifest::NetworkMode::Deny {
            return Ok(None);
        }
        let challenge = new_session_challenge();
        cmd.env(
            bookclerk_plugin_sdk::SESSION_CHALLENGE_ENV,
            hex::encode(challenge),
        );
        let rule = bookclerk_workerd::socket_proxy::LinkPolicy::isolate(policy);
        #[cfg(unix)]
        {
            let (host_end, launcher_end) = DuplexLink::pair().map_err(|err| {
                PluginError::message(format!("could not create the workerd egress link: {err}"))
            })?;
            let _ = start;
            let proxy =
                serve_host_socket_proxy(host_end, rule, Arc::clone(cancel), challenge, None)?;
            let fd = launcher_end.as_raw_fd();
            // SAFETY: the closure only calls async-signal-safe dup2/close.
            unsafe {
                cmd.pre_exec(move || {
                    bookclerk_sandbox::inherit_fd_at(fd, bookclerk_sandbox::WORKERD_EGRESS_FD)?;
                    if fd != bookclerk_sandbox::WORKERD_EGRESS_FD {
                        libc::close(fd);
                    }
                    Ok(())
                });
            }
            cmd.env(
                bookclerk_sandbox::WORKERD_EGRESS_ENV,
                format!("fd:{}", bookclerk_sandbox::WORKERD_EGRESS_FD),
            );
            Ok(Some(Self {
                proxy,
                launcher_end,
            }))
        }
        #[cfg(windows)]
        {
            let pipes = StdioEnds::pair_overlapped().map_err(|err| {
                PluginError::message(format!("could not create the workerd egress pipes: {err}"))
            })?;
            let StdioEnds {
                host_stdin,
                host_stdout,
                guest_stdin,
                guest_stdout,
            } = pipes;
            let proxy = serve_host_socket_proxy(
                host_stdout,
                host_stdin,
                rule,
                Arc::clone(cancel),
                challenge,
                None,
            )?;
            let confined = matches!(start, Start::Confined { .. });
            if confined {
                cmd.env(JAIL_HANDOFF_ENV, "1");
            } else {
                // Isolation is off: no jail takes a handoff line, so the
                // launcher inherits the halves (the host drops its copies
                // right after the spawn).
                for half in [&guest_stdin, &guest_stdout] {
                    half.set_inheritable(true).map_err(|err| {
                        PluginError::message(format!("workerd egress inherit: {err}"))
                    })?;
                }
                cmd.env(
                    bookclerk_sandbox::WORKERD_EGRESS_ENV,
                    format!("handle:{}", guest_stdin.handle_value()),
                );
                cmd.env(
                    bookclerk_sandbox::WORKERD_EGRESS_WRITE_ENV,
                    format!("handle:{}", guest_stdout.handle_value()),
                );
            }
            Ok(Some(Self {
                proxy,
                launcher_read: guest_stdin,
                launcher_write: guest_stdout,
                confined,
            }))
        }
    }

    /// Splits off the proxy once the launcher is spawned.
    ///
    /// # Returns
    ///
    /// The proxy (kept for the session) and, on Windows, the handoff line
    /// still to be written.
    fn started(
        self,
    ) -> (
        bookclerk_workerd::socket_proxy::ProxyServer,
        Option<WorkerdEgressHandoff>,
    ) {
        #[cfg(unix)]
        {
            // The child holds its copy now; the parent's end must close so
            // the host sees EOF when the launcher exits.
            drop(self.launcher_end);
            (self.proxy, Some(WorkerdEgressHandoff))
        }
        #[cfg(windows)]
        {
            (
                self.proxy,
                Some(WorkerdEgressHandoff {
                    read: self.launcher_read,
                    write: self.launcher_write,
                    confined: self.confined,
                }),
            )
        }
    }
}

/// Host-spawned gateway + native guest joined by inherited duplex links.
#[allow(clippy::too_many_arguments)]
async fn spawn_siblings(
    plugin: &DiscoveredPlugin,
    plan: &SpawnPlan,
    jail: &GuestJail,
    grant: &PluginGrant,
    extra_env: &[(&str, OsString)],
    id: &str,
    stderr_tail: Arc<Mutex<VecDeque<String>>>,
    calls: crate::call_scope::CallScope,
) -> Result<SpawnedParts> {
    let backend = plan.native_backend.as_ref().ok_or_else(|| {
        PluginError::message("native-behind-workerd spawn is missing the backend path")
    })?;
    let guest_start = jail.guest_start.as_ref().ok_or_else(|| {
        PluginError::message("native-behind-workerd jail plan is missing the guest start")
    })?;
    let session_dir = jail.session_dir.as_ref().ok_or_else(|| {
        PluginError::message("native-behind-workerd jail plan is missing the session directory")
    })?;

    // Outer Job before links, the proxy, or either sibling. A required failure
    // returns with nothing left running; the caller drops profiles and the
    // session directory.
    #[cfg(windows)]
    let session_job = match prepare_windows_session_job(jail, plan.runtime) {
        Ok(job) => job,
        Err(err) => return Err(err),
    };
    #[cfg(not(windows))]
    let session_job: Option<WindowsSessionJob> = None;

    // Unix links are socketpairs. Windows uses two unidirectional pipes per
    // link so a pending read cannot lock a write on the same pipe. Guest RPC
    // ends stay synchronous (Rust std aborts on overlapped stdin). Proxy ends
    // are overlapped on both peers because both wrap them in Tokio.
    #[cfg(unix)]
    let (rpc_gateway, rpc_guest) = DuplexLink::pair()
        .map_err(|err| PluginError::message(format!("could not create guest RPC link: {err}")))?;
    #[cfg(unix)]
    let (proxy_gateway, proxy_guest) = DuplexLink::pair().map_err(|err| {
        PluginError::message(format!("could not create socket-proxy link: {err}"))
    })?;
    #[cfg(windows)]
    let rpc_pipes = StdioEnds::pair()
        .map_err(|err| PluginError::message(format!("could not create guest RPC pipes: {err}")))?;
    #[cfg(windows)]
    let proxy_pipes = StdioEnds::pair_overlapped().map_err(|err| {
        PluginError::message(format!("could not create socket-proxy pipes: {err}"))
    })?;

    tracing::debug!(
        plugin = %id,
        gateway = %plan.launcher.display(),
        guest = %backend.display(),
        session = %session_dir.display(),
        "starting native-behind-workerd siblings"
    );

    let mut gateway_cmd = command_for_start(&jail.start, &plan.launcher, &plan.args);
    apply_common_env(&mut gateway_cmd, plugin, id);
    inject_workerd_grant_env(&mut gateway_cmd, grant);
    if let Some(workerd_bin) = &plan.workerd_bin {
        gateway_cmd.env(WORKERD_BIN_ENV, workerd_bin);
    }
    apply_temp_and_home(&mut gateway_cmd, session_dir, session_dir);
    gateway_cmd.env(WORKERD_STATE_DIR_ENV, session_dir);
    apply_spec_env(&mut gateway_cmd, &jail.start)?;
    gateway_cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut guest_cmd = command_for_start(guest_start, backend, &[]);
    apply_common_env(&mut guest_cmd, plugin, id);
    apply_user_agent_env(&mut guest_cmd, grant);
    apply_temp_and_home(&mut guest_cmd, &jail.scratch, &jail.data);
    apply_gpu_env(&mut guest_cmd, guest_start, &jail.data);
    #[cfg(unix)]
    if let Some(dir) = jail.guest_ipc.as_ref().and_then(|ipc| ipc.path()) {
        guest_cmd.env(bookclerk_plugin_sdk::GUEST_IPC_DIR_ENV, dir);
    }
    apply_spec_env(&mut guest_cmd, guest_start)?;
    for (key, value) in extra_env {
        guest_cmd.env(*key, value);
    }
    guest_cmd.stderr(Stdio::piped()).kill_on_drop(true);

    // The unsandboxed host serves the CONNECT mux. A jailed gateway cannot
    // dial the host's loopback on Windows (no machine-wide exemption), and
    // the same host-side check is the policy boundary on every OS.
    // The cancel flag exists before either sibling so a revoke during startup
    // reaches the proxy and the initial describe. The challenge is delivered
    // only in the guest environment; the fd number is not the session identity.
    let cancel = Arc::new(AtomicBool::new(false));
    let challenge = new_session_challenge();
    guest_cmd.env(
        bookclerk_plugin_sdk::SESSION_CHALLENGE_ENV,
        hex::encode(challenge),
    );
    // Host-only. The guest learns the tag by asking the proxy, not from env.
    let channel_tag = prepare_channel_tag(session_dir)?;
    #[cfg(unix)]
    let proxy = serve_host_socket_proxy(
        proxy_gateway,
        grant.egress_policy(),
        Arc::clone(&cancel),
        challenge,
        channel_tag.as_deref(),
    )?;
    #[cfg(windows)]
    let proxy = serve_host_socket_proxy(
        proxy_pipes.host_stdout,
        proxy_pipes.host_stdin,
        grant.egress_policy(),
        Arc::clone(&cancel),
        challenge,
        channel_tag.as_deref(),
    )?;

    #[cfg(unix)]
    {
        inherit_unix_gateway(&mut gateway_cmd, &rpc_gateway);
        inherit_unix_guest(&mut guest_cmd, rpc_guest, &proxy_guest)?;
    }
    #[cfg(windows)]
    {
        guest_cmd.stdin(Stdio::piped()).stdout(Stdio::null());
        gateway_cmd.env(JAIL_HANDOFF_ENV, "1");
        guest_cmd.env(JAIL_HANDOFF_ENV, "1");
    }

    let mut gateway = with_fd_spawn_lock(|| gateway_cmd.spawn()).map_err(|err| {
        PluginError::message(format!("could not start gateway for `{id}`: {err}"))
    })?;
    #[cfg(unix)]
    let gateway_identity = ProcessIdentity::capture(gateway.id());
    // Created before the handoff so the jail cannot finish CreateProcess
    // first and miss the event.
    #[cfg(windows)]
    let jail_ready = {
        let pid = gateway.id().ok_or_else(|| {
            PluginError::message(format!("gateway for `{id}` did not report a pid"))
        })?;
        bookclerk_sandbox::JailReady::create(pid).map_err(|err| {
            PluginError::message(format!("could not create the jail-ready event: {err}"))
        })?
    };
    if let Some(stderr) = gateway.stderr.take() {
        forward_guest_stderr(
            id.to_string(),
            "gateway",
            stderr,
            Arc::clone(&stderr_tail),
            calls.clone(),
        );
    }

    #[cfg(windows)]
    {
        // Longer than the jail's `Local\bookclerk-dacl-tx` wait (120s) so a
        // launch queued behind other grants is not killed while it still holds
        // or waits for that mutex. The e2e spawn deadline is longer than this.
        const READY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(180);
        // Join the session Job before the handoff. The jail blocks on that
        // line, so its child is created only after the jail is already in the Job.
        if let Some(job) = session_job.as_ref() {
            assign_job(job, &gateway)?;
        }
        let gateway_pid = gateway.id().unwrap_or(0);
        note_spawn_stage(&format!(
            "handoff gateway begin pid={gateway_pid} plugin={id}"
        ));
        if let Err(err) =
            windows_handoff_gateway(&mut gateway, &rpc_pipes.host_stdout, &rpc_pipes.host_stdin)
                .await
        {
            let _ = gateway.kill().await;
            return Err(err);
        }
        note_spawn_stage(&format!(
            "handoff gateway wrote pid={gateway_pid} plugin={id}"
        ));
        let ready_deadline = tokio::time::Instant::now() + READY_TIMEOUT;
        let mut last_ready_note = tokio::time::Instant::now();
        note_spawn_stage(&format!(
            "jail-ready wait begin pid={gateway_pid} plugin={id}"
        ));
        loop {
            if last_ready_note.elapsed() >= std::time::Duration::from_secs(15) {
                let status = match gateway.try_wait() {
                    Ok(Some(code)) => format!("exited:{code}"),
                    Ok(None) => "running".to_string(),
                    Err(err) => format!("wait-error:{err}"),
                };
                note_spawn_stage(&format!(
                    "jail-ready still waiting pid={gateway_pid} status={status} plugin={id}"
                ));
                last_ready_note = tokio::time::Instant::now();
            }
            match jail_ready.is_signaled() {
                Ok(true) => break,
                Ok(false) => {}
                Err(err) => {
                    let _ = gateway.kill().await;
                    return Err(PluginError::message(format!(
                        "jail-ready wait failed for `{id}`: {err}\n{}",
                        spawn_failure_detail(&mut gateway, None, &stderr_tail)
                    )));
                }
            }
            if gateway
                .try_wait()
                .map_err(|err| PluginError::message(format!("gateway wait: {err}")))?
                .is_some()
            {
                return Err(PluginError::message(format!(
                    "gateway for `{id}` exited before its child started\n{}",
                    spawn_failure_detail(&mut gateway, None, &stderr_tail)
                )));
            }
            if tokio::time::Instant::now() >= ready_deadline {
                let _ = gateway.kill().await;
                return Err(PluginError::message(format!(
                    "gateway for `{id}` did not start its child within {}s\n{}",
                    READY_TIMEOUT.as_secs(),
                    spawn_failure_detail(&mut gateway, None, &stderr_tail)
                )));
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        note_spawn_stage(&format!(
            "jail-ready signaled pid={gateway_pid} plugin={id}"
        ));
    }

    let guest_spawn = with_fd_spawn_lock(|| guest_cmd.spawn());
    let mut guest = match guest_spawn {
        Ok(child) => child,
        Err(err) => {
            #[cfg(unix)]
            if let Some(identity) = gateway_identity.as_ref() {
                identity.kill_if_same();
            }
            let _ = gateway.kill().await;
            return Err(PluginError::message(format!(
                "could not start native guest for `{id}`: {err}\n{}",
                spawn_failure_detail(&mut gateway, None, &stderr_tail)
            )));
        }
    };
    if let Some(stderr) = guest.stderr.take() {
        forward_guest_stderr(
            id.to_string(),
            "guest",
            stderr,
            Arc::clone(&stderr_tail),
            calls.clone(),
        );
    }

    #[cfg(windows)]
    {
        let guest_pid = guest.id().unwrap_or(0);
        note_spawn_stage(&format!("handoff guest begin pid={guest_pid} plugin={id}"));
        if let Some(job) = session_job.as_ref() {
            if let Err(err) = assign_job(job, &guest) {
                let _ = gateway.kill().await;
                let _ = guest.kill().await;
                return Err(err);
            }
        }
        if let Err(err) = windows_handoff_guest(
            &mut guest,
            &rpc_pipes.guest_stdin,
            &rpc_pipes.guest_stdout,
            &proxy_pipes.guest_stdin,
            &proxy_pipes.guest_stdout,
        )
        .await
        {
            let _ = gateway.kill().await;
            let _ = guest.kill().await;
            return Err(err);
        }
        note_spawn_stage(&format!("handoff guest wrote pid={guest_pid} plugin={id}"));
    }
    #[cfg(unix)]
    {
        let _ = (rpc_gateway, proxy_guest);
    }

    #[cfg(unix)]
    let identities = SiblingIdentities {
        gateway: gateway_identity,
        guest: ProcessIdentity::capture(guest.id()),
    };
    #[cfg(not(unix))]
    let identities = SiblingIdentities::default();
    let stdin = match gateway.stdin.take() {
        Some(stdin) => stdin,
        None => {
            identities.kill_matching();
            let _ = gateway.kill().await;
            let _ = guest.kill().await;
            return Err(PluginError::message("gateway stdin missing"));
        }
    };
    let stdout = match gateway.stdout.take() {
        Some(stdout) => stdout,
        None => {
            identities.kill_matching();
            let _ = gateway.kill().await;
            let _ = guest.kill().await;
            return Err(PluginError::message("gateway stdout missing"));
        }
    };
    let gateway_pid = gateway.id();
    let guest_pid = guest.id();
    note_spawn_stage(&format!(
        "siblings started gateway_pid={} guest_pid={} plugin={id}",
        gateway_pid.unwrap_or(0),
        guest_pid.unwrap_or(0)
    ));
    Ok(SpawnedParts {
        child: gateway,
        guest: Some(guest),
        stdin,
        stdout,
        gateway_pid,
        guest_pid,
        session_job,
        cancel,
        proxy: Some(proxy),
        identities,
    })
}

/// Windows `DETACHED_PROCESS`: start without the host's console.
///
/// A process attached to the daemon's console gets its Ctrl+C and dies at
/// once (0xC000013A), taking the guest with it before the daemon can stop
/// plugins in order. Detached, plugin processes stop only when the host
/// stops them. Their stdio are pipes, so nothing needs the console.
#[cfg(windows)]
const DETACHED_PROCESS: u32 = 0x0000_0008;

/// `bookclerk-jail -- program args`, or `program args` when unconfined.
fn command_for_start(start: &Start, program: &std::path::Path, args: &[String]) -> Command {
    match start {
        Start::Confined { launcher, .. } => {
            let mut cmd = Command::new(launcher);
            cmd.arg("--").arg(program).args(args);
            // A session of its own keeps the guest off the terminal the host
            // was started from. It is also a new process group, so shutdown can
            // signal the jail and its grandchildren (pinned `workerd`) together.
            // A lone SIGKILL of the jail skips its `Drop` and leaves `workerd`
            // holding the session dir.
            bookclerk_sandbox::start_in_new_session(cmd.as_std_mut());
            #[cfg(windows)]
            cmd.creation_flags(DETACHED_PROCESS);
            cmd
        }
        Start::Unconfined { reason } => {
            tracing::warn!(
                %reason,
                program = %program.display(),
                "starting plugin process WITHOUT a jail; it can reach everything this user can"
            );
            let mut cmd = Command::new(program);
            cmd.args(args);
            bookclerk_sandbox::start_in_new_session(cmd.as_std_mut());
            #[cfg(windows)]
            cmd.creation_flags(DETACHED_PROCESS);
            cmd
        }
    }
}

/// SIGKILL `pid`'s process group. No-op when the group is already gone.
///
/// Spawn starts the guest in its own session, so `pid` is the group leader. Callers must
/// confirm the pid still names that leader ([`ProcessIdentity::kill_if_same`]);
/// a recycled pid must not be signalled. A descendant that has called `setsid`
/// is in a new session and is outside this group. Without a delegated cgroup,
/// this path does not own that descendant.
#[cfg(unix)]
pub(crate) fn kill_process_group(pid: u32) {
    unsafe {
        libc::kill(-(pid as i32), libc::SIGKILL);
    }
}

/// SIGTERM `pid`'s process group: ask every process in it to stop.
///
/// Same preconditions as [`kill_process_group`]; callers confirm the pid
/// still names the leader ([`ProcessIdentity::terminate_if_same`]).
#[cfg(unix)]
pub(crate) fn terminate_process_group(pid: u32) {
    unsafe {
        libc::kill(-(pid as i32), libc::SIGTERM);
    }
}

/// Start time of a process, used to detect pid reuse.
#[cfg(unix)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProcessStart {
    /// Linux `/proc/<pid>/stat` field 22, in clock ticks since boot.
    #[cfg(target_os = "linux")]
    LinuxTicks(u64),
    /// macOS `kinfo_proc` start timeval (`kp_proc.p_starttime`).
    #[cfg(target_os = "macos")]
    MacMicros { sec: u64, usec: u64 },
}

/// Pid plus the start time observed when the child was spawned.
#[cfg(unix)]
#[derive(Clone, Debug)]
pub(crate) struct ProcessIdentity {
    pid: u32,
    start: ProcessStart,
}

#[cfg(unix)]
impl ProcessIdentity {
    /// Read the start time before any wait. `None` when the pid or the start
    /// time cannot be read; callers then must not signal the process group.
    pub(crate) fn capture(pid: Option<u32>) -> Option<Self> {
        let pid = pid?;
        let start = read_process_start(pid)?;
        Some(Self { pid, start })
    }

    fn still_same(&self) -> bool {
        match read_process_start(self.pid) {
            Some(start) => start == self.start,
            None => false,
        }
    }

    /// SIGKILL the process group only while `pid` still has this start time.
    ///
    /// The leader may already be a zombie. Reaping it first makes
    /// [`Self::still_same`] fail, and the rest of the group is left alive.
    pub(crate) fn kill_if_same(&self) {
        if !self.still_same() {
            tracing::warn!(
                pid = self.pid,
                "refusing to signal a process group whose start time no longer matches"
            );
            return;
        }
        kill_process_group(self.pid);
    }

    /// SIGTERM the process group only while `pid` still has this start time.
    pub(crate) fn terminate_if_same(&self) {
        if self.still_same() {
            terminate_process_group(self.pid);
        }
    }

    /// Same pid with a start time that cannot match a live process.
    #[cfg(test)]
    fn with_bogus_start(mut self) -> Self {
        self.start = match self.start {
            #[cfg(target_os = "linux")]
            ProcessStart::LinuxTicks(ticks) => ProcessStart::LinuxTicks(ticks.wrapping_add(1)),
            #[cfg(target_os = "macos")]
            ProcessStart::MacMicros { sec, usec } => ProcessStart::MacMicros {
                sec: sec.wrapping_add(1),
                usec,
            },
        };
        self
    }
}

/// Leaders recorded at spawn. Empty on Windows, where the session Job is the tree.
#[derive(Clone, Default)]
pub(crate) struct SiblingIdentities {
    #[cfg(unix)]
    pub gateway: Option<ProcessIdentity>,
    #[cfg(unix)]
    pub guest: Option<ProcessIdentity>,
}

impl SiblingIdentities {
    /// Ask the native guest's group, if its start time still matches, to
    /// stop (SIGTERM). Unix only.
    #[cfg(unix)]
    pub(crate) fn terminate_guest(&self) {
        if let Some(identity) = &self.guest {
            identity.terminate_if_same();
        }
    }

    /// Ask the gateway's group, if its start time still matches, to stop
    /// (SIGTERM). Unix only.
    #[cfg(unix)]
    pub(crate) fn terminate_gateway(&self) {
        if let Some(identity) = &self.gateway {
            identity.terminate_if_same();
        }
    }

    /// Signal each recorded group whose start time still matches.
    pub(crate) fn kill_matching(&self) {
        #[cfg(unix)]
        {
            if let Some(identity) = &self.gateway {
                identity.kill_if_same();
            }
            if let Some(identity) = &self.guest {
                identity.kill_if_same();
            }
        }
    }
}

/// True when `pid` is a child that has exited and has not been reaped.
///
/// `waitid` with `WNOWAIT` leaves the zombie in place so
/// [`ProcessIdentity::kill_if_same`] can still read its start time. A later
/// `wait` collects it. A descendant that called `setsid` is not in this
/// process group; this function does not claim that descendant.
#[cfg(unix)]
pub(crate) fn exited_without_reaping(pid: u32) -> bool {
    let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::zeroed();
    let rc = unsafe {
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            info.as_mut_ptr(),
            libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
        )
    };
    if rc != 0 {
        return false;
    }
    unsafe { info.assume_init().si_pid() == pid as libc::pid_t }
}

/// True when `pid` still has a running process.
///
/// A zombie child counts as exited. A recycled pid can look alive; callers
/// that still hold the session use this only to decide whether to respawn.
#[cfg(unix)]
pub(crate) fn process_still_running(pid: u32) -> bool {
    if exited_without_reaping(pid) {
        return false;
    }
    let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
    if rc == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// True when `pid` still has a running process.
#[cfg(windows)]
#[allow(unsafe_code)]
pub(crate) fn process_still_running(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(handle, &mut code);
        let _ = CloseHandle(handle);
        ok != 0 && code == STILL_ACTIVE as u32
    }
}

/// Capture identities for leaders that exist right now.
fn sibling_identities(gateway: Option<&Child>, guest: Option<&Child>) -> SiblingIdentities {
    #[cfg(unix)]
    {
        SiblingIdentities {
            gateway: gateway.and_then(|child| ProcessIdentity::capture(child.id())),
            guest: guest.and_then(|child| ProcessIdentity::capture(child.id())),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (gateway, guest);
        SiblingIdentities::default()
    }
}

/// Linux starttime: the 20th whitespace token after the last `)` in `/proc/pid/stat`.
#[cfg(target_os = "linux")]
fn linux_start_ticks(stat: &str) -> Option<u64> {
    let rest = stat.rsplit_once(')')?.1;
    rest.split_whitespace().nth(19)?.parse().ok()
}

#[cfg(target_os = "linux")]
fn read_process_start(pid: u32) -> Option<ProcessStart> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    linux_start_ticks(&text).map(ProcessStart::LinuxTicks)
}

/// Size in bytes of macOS `struct kinfo_proc` on 64-bit targets (x86_64 and
/// arm64), the record `sysctl(KERN_PROC_PID)` writes for one process.
#[cfg(target_os = "macos")]
const KINFO_PROC_SIZE: usize = 648;

/// Byte offset of `kp_proc.p_un.__p_starttime.tv_sec` (`i64` seconds) in
/// `struct kinfo_proc`; the start time shares a union with two pointers at
/// the front of `struct extern_proc`.
#[cfg(target_os = "macos")]
const KINFO_START_SEC_OFFSET: usize = 0;

/// Byte offset of `kp_proc.p_un.__p_starttime.tv_usec` (`i32` microseconds).
#[cfg(target_os = "macos")]
const KINFO_START_USEC_OFFSET: usize = 8;

/// Byte offset of `kp_proc.p_pid` (`i32`), after the start-time union, the
/// `p_vmspace` and `p_sigacts` pointers, `p_flag` and the padded `p_stat`.
#[cfg(target_os = "macos")]
const KINFO_PID_OFFSET: usize = 40;

/// Buffer for one `struct kinfo_proc`, aligned like the kernel's record.
#[cfg(target_os = "macos")]
#[repr(C, align(8))]
struct KinfoProcBuf([u8; KINFO_PROC_SIZE]);

/// `N` native-endian bytes of `buf` starting at `offset`.
#[cfg(target_os = "macos")]
fn kinfo_bytes<const N: usize>(buf: &[u8], offset: usize) -> Option<[u8; N]> {
    buf.get(offset..offset.checked_add(N)?)?.try_into().ok()
}

/// Start time and pid from one `struct kinfo_proc` record.
///
/// # Arguments
///
/// * `buf` - the bytes `sysctl(KERN_PROC_PID)` wrote.
///
/// # Returns
///
/// `(pid, start)`, or `None` when the record is short or its start time is
/// negative.
#[cfg(target_os = "macos")]
fn parse_kinfo_proc(buf: &[u8]) -> Option<(i32, ProcessStart)> {
    if buf.len() != KINFO_PROC_SIZE {
        return None;
    }
    let sec = i64::from_ne_bytes(kinfo_bytes(buf, KINFO_START_SEC_OFFSET)?);
    let usec = i32::from_ne_bytes(kinfo_bytes(buf, KINFO_START_USEC_OFFSET)?);
    let pid = i32::from_ne_bytes(kinfo_bytes(buf, KINFO_PID_OFFSET)?);
    Some((
        pid,
        ProcessStart::MacMicros {
            sec: u64::try_from(sec).ok()?,
            usec: u64::try_from(usec).ok()?,
        },
    ))
}

/// Read `pid`'s start time with `sysctl(CTL_KERN, KERN_PROC, KERN_PROC_PID)`.
///
/// Unlike `proc_pidinfo(PROC_PIDTBSDINFO)`, which fails for a zombie, the
/// sysctl also searches exited processes that have not been reaped. The
/// leader of a plugin's process group is often exactly that when cleanup
/// runs ([`exited_without_reaping`]), and [`ProcessIdentity::kill_if_same`]
/// must still recognise it to signal the rest of the group.
#[cfg(target_os = "macos")]
fn read_process_start(pid: u32) -> Option<ProcessStart> {
    let pid = libc::pid_t::try_from(pid).ok()?;
    let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, pid];
    let mut buf = KinfoProcBuf([0; KINFO_PROC_SIZE]);
    let mut len: libc::size_t = KINFO_PROC_SIZE;
    let mib_len = libc::c_uint::try_from(mib.len()).ok()?;
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib_len,
            buf.0.as_mut_ptr().cast::<libc::c_void>(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    // No such process: the call succeeds and writes nothing.
    if rc != 0 {
        return None;
    }
    let (record_pid, start) = parse_kinfo_proc(buf.0.get(..len)?)?;
    (record_pid == pid).then_some(start)
}

/// Host journal of package SIDs and paths.
///
/// Drop revokes remaining entries. A failed revoke rewrites the host-only
/// record named from [`persist_dir`](Self::persist_dir) when that directory is
/// set. The file is also written before ACEs are granted, so a failed rewrite
/// leaves that earlier record for the next session plan. The record is not
/// inside the session directory: the gateway jail can write only that directory.
#[cfg(windows)]
pub(crate) struct AclJournal {
    entries: Vec<bookclerk_sandbox::spawn::AclJournalEntry>,
    /// Session directory this journal belongs to. The record itself is
    /// `acl-journals/<session>.json` in the parent plugin-state directory.
    persist_dir: Option<PathBuf>,
    /// Held from before ACE grants until this journal is dropped, so a
    /// concurrent session plan does not reap this live directory.
    owner: Option<JournalOwnerLock>,
}

#[cfg(windows)]
impl AclJournal {
    pub(crate) fn take_entries(&mut self) -> Vec<bookclerk_sandbox::spawn::AclJournalEntry> {
        std::mem::take(&mut self.entries)
    }

    pub(crate) fn restore_entries(
        &mut self,
        entries: Vec<bookclerk_sandbox::spawn::AclJournalEntry>,
    ) {
        self.entries = entries;
    }

    #[cfg(test)]
    pub(crate) fn from_entries_for_test(
        entries: Vec<bookclerk_sandbox::spawn::AclJournalEntry>,
        persist_dir: Option<PathBuf>,
    ) -> Self {
        Self {
            entries,
            persist_dir,
            owner: None,
        }
    }
}

#[cfg(windows)]
impl Drop for AclJournal {
    fn drop(&mut self) {
        if self.entries.is_empty() {
            return;
        }
        if let Err(err) = bookclerk_sandbox::spawn::revoke_acl_journal_retain(&mut self.entries) {
            tracing::warn!(error = %err, "host ACL journal revoke failed");
            let Some(dir) = &self.persist_dir else {
                return;
            };
            // An unreadable pending file is renamed aside. The grants still in
            // memory were not revoked, so they are written as a fresh durable
            // journal. Returning here would drop them: they are in neither the
            // rejected file nor `session-*.json`, and the next sweep never
            // sees them.
            persist_unrevoked_acl_journal(dir, std::mem::take(&mut self.entries));
        } else if let Some(dir) = &self.persist_dir {
            // In-memory grants were revoked. A record this process can parse is
            // deleted. One it cannot parse is renamed aside so the bytes remain
            // and later sweeps are not stuck on `session-*.json`.
            match read_pending_acl_journal(dir) {
                Ok(_) => {
                    let _ = write_pending_acl_journal(dir, &[]);
                    let _ = remove_owner_lock_file(dir);
                }
                Err(err) if err.kind() == std::io::ErrorKind::InvalidData => {
                    note_rejected_acl_journal(dir, &err);
                }
                Err(_) => {}
            }
        }
    }
}

/// Sibling of `session-*` under the plugin state root.
///
/// The gateway jail's only write grant is the session directory. This directory
/// is host-created and is not on that grant, so a gateway cannot create,
/// rewrite, or delete the journal or its owner lock.
const ACL_JOURNAL_DIR: &str = "acl-journals";

/// Directory lock shared by owner-lock create and orphan unlink.
///
/// Held only across open+`try_lock` of a session lock, or across the orphan
/// scan. A sweep cannot unlink a lock file in the gap after another process
/// has opened it and before that process calls `try_lock`.
const ACL_JOURNAL_SWEEP_LOCK: &str = ".sweep.lock";

/// Host paths for one session. None of them are inside the session directory.
struct HostJournalPaths {
    journal: PathBuf,
    lock_file: PathBuf,
    tmp: PathBuf,
}

/// `acl-journals/<session>.json` and `<session>.lock` beside `session_dir`.
///
/// The session name must be `session-*` with no extra dots, so a journal file
/// cannot be aimed at another path by its own name.
fn host_journal_paths(session_dir: &std::path::Path) -> std::io::Result<HostJournalPaths> {
    let name = session_dir
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| name.starts_with("session-") && !name.contains(['/', '\\', '.']))
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "ACL journal requires a session-* directory name",
            )
        })?;
    let parent = session_dir.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "ACL journal requires a plugin-state parent",
        )
    })?;
    let dir = parent.join(ACL_JOURNAL_DIR);
    Ok(HostJournalPaths {
        journal: dir.join(format!("{name}.json")),
        lock_file: dir.join(format!("{name}.lock")),
        tmp: dir.join(format!("{name}.json.tmp")),
    })
}

fn ensure_host_journal_dir(paths: &HostJournalPaths) -> std::io::Result<()> {
    let Some(dir) = paths.journal.parent() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "ACL journal path has no parent",
        ));
    };
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(windows)]
    {
        bookclerk_sandbox::spawn::protect_host_journal_dir(dir).map_err(|err| {
            std::io::Error::other(format!(
                "could not protect the ACL journal directory {}: {err}",
                dir.display()
            ))
        })?;
    }
    Ok(())
}

/// Exclusive lock held for the life of a session that has a pre-grant journal.
///
/// The next session plan retries every `acl-journals/session-*.json`. A live
/// session has that file too, so the sweep skips one while this lock is held.
/// The lock file is in that same host-only directory. Process exit releases it.
///
/// Drop unlocks explicitly before closing. Closing alone does not release a
/// `flock`: the lock belongs to the open file description, and a sibling
/// `Command::spawn` that forked while this file was open shares that
/// description until its `exec` closes the `O_CLOEXEC` copy. Until then the
/// session would still look live to the sweep.
struct JournalOwnerLock {
    // Held open so the exclusive lock survives until this session drops.
    _file: std::fs::File,
    lock_path: PathBuf,
}

impl Drop for JournalOwnerLock {
    fn drop(&mut self) {
        let _ = fs4::FileExt::unlock(&self._file);
    }
}

impl JournalOwnerLock {
    /// Take the lock without blocking. `Ok(None)` means another live owner holds it.
    fn try_take(session_dir: &std::path::Path) -> std::io::Result<Option<Self>> {
        let paths = host_journal_paths(session_dir)?;
        ensure_host_journal_dir(&paths)?;
        let journals = paths.journal.parent().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "ACL journal path has no parent",
            )
        })?;
        // Released before this returns. The session lock is already held, so
        // an orphan sweep cannot unlink this file in the open-to-lock gap.
        let _sweep = JournalSweepLock::acquire(journals)?;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&paths.lock_file)?;
        match fs4::FileExt::try_lock(&file) {
            Ok(()) => Ok(Some(Self {
                _file: file,
                lock_path: paths.lock_file,
            })),
            Err(fs4::TryLockError::WouldBlock) => Ok(None),
            Err(fs4::TryLockError::Error(err)) => Err(err),
        }
    }

    #[cfg(any(windows, test))]
    fn acquire(session_dir: &std::path::Path) -> Result<Self> {
        match Self::try_take(session_dir) {
            Ok(Some(lock)) => Ok(lock),
            Ok(None) => Err(PluginError::message(
                "could not lock the ACL journal before granting package access: lock is already held",
            )),
            Err(err) => Err(PluginError::message(format!(
                "could not lock the ACL journal before granting package access: {err}"
            ))),
        }
    }

    fn delete_file(&self) {
        let _ = std::fs::remove_file(&self.lock_path);
    }
}

/// Directory lock shared by session-lock create and orphan unlink.
///
/// Held only for that short section. Drop closes the file and releases the
/// lock. Do not acquire this twice in one process: a nested `flock` can
/// deadlock or drop the outer lock on unlock. The session lock stays a
/// non-blocking `try_lock`.
///
/// Drop unlocks explicitly for the same reason as [`JournalOwnerLock`]: a
/// concurrent fork can still share the file description after close.
struct JournalSweepLock {
    _file: std::fs::File,
}

impl Drop for JournalSweepLock {
    fn drop(&mut self) {
        let _ = fs4::FileExt::unlock(&self._file);
    }
}

impl JournalSweepLock {
    fn acquire(journals: &std::path::Path) -> std::io::Result<Self> {
        std::fs::create_dir_all(journals)?;
        let path = journals.join(ACL_JOURNAL_SWEEP_LOCK);
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        fs4::FileExt::lock(&file)?;
        Ok(Self { _file: file })
    }
}

fn remove_owner_lock_file(session_dir: &std::path::Path) -> std::io::Result<()> {
    let paths = host_journal_paths(session_dir)?;
    match std::fs::remove_file(&paths.lock_file) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct PendingAclEntry {
    path: String,
    package_sid: String,
    is_dir: bool,
    propagate: bool,
}

fn pending_acl_journal_path(session_dir: &std::path::Path) -> std::io::Result<PathBuf> {
    Ok(host_journal_paths(session_dir)?.journal)
}

/// Write the complete journal before any package-SID ACE is granted.
///
/// Failure is returned to the spawn caller. The jail is not started, so no
/// grant is applied without a record the next session plan can retry.
#[cfg(any(windows, test))]
fn persist_planned_acl_journal(
    session_dir: &std::path::Path,
    entries: &[bookclerk_sandbox::spawn::AclJournalEntry],
) -> Result<()> {
    if entries.is_empty() {
        return Ok(());
    }
    validate_acl_journal(entries).map_err(|err| {
        PluginError::message(format!(
            "could not persist the ACL journal before granting package access: {err}"
        ))
    })?;
    write_pending_acl_journal(session_dir, entries).map_err(|err| {
        PluginError::message(format!(
            "could not persist the ACL journal before granting package access: {err}"
        ))
    })
}

/// AppContainer package SID from `DeriveAppContainerSidFromAppContainerName`.
///
/// Exactly seven decimal sub-authorities after `S-1-15-2-`. That rejects the
/// well-known group SIDs `S-1-15-2-1` (ALL APPLICATION PACKAGES) and
/// `S-1-15-2-2` (ALL RESTRICTED APPLICATION PACKAGES). `REVOKE_ACCESS` for
/// either of those would strip ACEs other apps depend on.
fn package_sid_allowed(sid: &str) -> bool {
    let Some(rest) = sid.strip_prefix("S-1-15-2-") else {
        return false;
    };
    let mut count = 0usize;
    for part in rest.split('-') {
        if part.is_empty()
            || part.len() > 10
            || !part.chars().all(|c| c.is_ascii_digit())
            || (part.len() > 1 && part.starts_with('0'))
        {
            return false;
        }
        count += 1;
    }
    count == 7
}

/// Absolute local path. UNC, device paths, and `..` are rejected.
fn journal_path_allowed(path: &std::path::Path) -> bool {
    let raw = path.to_string_lossy();
    if raw.is_empty() || raw.contains('\0') {
        return false;
    }
    if raw.starts_with(r"\\") || raw.starts_with("//") {
        let verbatim = raw.starts_with(r"\\?\") || raw.starts_with("//?/");
        if !verbatim {
            return false;
        }
        let rest = &raw[4..];
        let lower = rest.to_ascii_lowercase();
        if lower.starts_with(r"unc\") || lower.starts_with("unc/") {
            return false;
        }
        let mut chars = rest.chars();
        let Some(drive) = chars.next() else {
            return false;
        };
        if !drive.is_ascii_alphabetic() || chars.next() != Some(':') {
            return false;
        }
    } else if !path.is_absolute() {
        return false;
    }
    !path
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
}

fn validate_acl_journal(
    entries: &[bookclerk_sandbox::spawn::AclJournalEntry],
) -> std::io::Result<()> {
    let mut sids = std::collections::BTreeSet::new();
    for entry in entries {
        if !package_sid_allowed(&entry.package_sid) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "ACL journal package SID {} is not a seven-RID AppContainer SID",
                    entry.package_sid
                ),
            ));
        }
        if !journal_path_allowed(&entry.path) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "ACL journal path {} is not a local absolute path; UNC shares and device paths are rejected (map a drive or use the S3 destination)",
                    entry.path.display()
                ),
            ));
        }
        sids.insert(entry.package_sid.as_str());
        if sids.len() > 2 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "ACL journal names more than two package SIDs",
            ));
        }
    }
    Ok(())
}

fn read_pending_acl_journal(
    session_dir: &std::path::Path,
) -> std::io::Result<Vec<bookclerk_sandbox::spawn::AclJournalEntry>> {
    let path = pending_acl_journal_path(session_dir)?;
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let bytes = std::fs::read(&path)?;
    let pending: Vec<PendingAclEntry> = serde_json::from_slice(&bytes)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    let entries: Vec<_> = pending
        .into_iter()
        .map(|entry| bookclerk_sandbox::spawn::AclJournalEntry {
            path: PathBuf::from(entry.path),
            package_sid: entry.package_sid,
            is_dir: entry.is_dir,
            propagate: entry.propagate,
        })
        .collect();
    validate_acl_journal(&entries)?;
    Ok(entries)
}

fn write_pending_acl_journal(
    session_dir: &std::path::Path,
    entries: &[bookclerk_sandbox::spawn::AclJournalEntry],
) -> std::io::Result<()> {
    let paths = host_journal_paths(session_dir)?;
    if entries.is_empty() {
        match std::fs::remove_file(&paths.journal) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        return Ok(());
    }
    ensure_host_journal_dir(&paths)?;
    let pending: Vec<PendingAclEntry> = entries
        .iter()
        .map(|entry| PendingAclEntry {
            path: entry.path.to_string_lossy().into_owned(),
            package_sid: entry.package_sid.clone(),
            is_dir: entry.is_dir,
            propagate: entry.propagate,
        })
        .collect();
    let body = serde_json::to_vec_pretty(&pending)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    // Replace the destination only by rename. A failed write or a failed
    // rename leaves the earlier host journal in place. Every non-empty write
    // syncs the temp file and the rename, including a failed-revoke rewrite:
    // a plain rename can commit the directory entry and leave a zero-filled
    // file if power is lost before the data is flushed. The temp file is in
    // the host-only directory, not the session directory the gateway can write.
    {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&paths.tmp)?;
        std::io::Write::write_all(&mut file, &body)?;
        file.sync_all()?;
    }
    replace_journal_file(&paths.tmp, &paths.journal)
}

fn replace_journal_file(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        replace_journal_file_write_through(from, to)
    }
    #[cfg(not(windows))]
    {
        std::fs::rename(from, to)?;
        if let Some(parent) = to.parent() {
            let dir = std::fs::File::open(parent)?;
            dir.sync_all()?;
        }
        Ok(())
    }
}

#[cfg(windows)]
#[allow(unsafe_code)] // MoveFileExW with WRITE_THROUGH; same boundary as bookclerk-config.
fn replace_journal_file_write_through(
    from: &std::path::Path,
    to: &std::path::Path,
) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    fn wide(path: &std::path::Path) -> Vec<u16> {
        path.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }
    let src = wide(from);
    let dst = wide(to);
    // SAFETY: both buffers are NUL-terminated and live until this returns.
    let ok = unsafe {
        MoveFileExW(
            src.as_ptr(),
            dst.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn same_acl_grant(
    left: &bookclerk_sandbox::spawn::AclJournalEntry,
    right: &bookclerk_sandbox::spawn::AclJournalEntry,
) -> bool {
    left.path == right.path
        && left.package_sid == right.package_sid
        && left.is_dir == right.is_dir
        && left.propagate == right.propagate
}

fn extend_unique_journal(
    dest: &mut Vec<bookclerk_sandbox::spawn::AclJournalEntry>,
    extra: impl IntoIterator<Item = bookclerk_sandbox::spawn::AclJournalEntry>,
) {
    for entry in extra {
        if dest.iter().any(|have| same_acl_grant(have, &entry)) {
            continue;
        }
        dest.push(entry);
    }
}

/// Revoke `entries` plus the host-only record for `session_dir`.
///
/// The record is `acl-journals/<session>.json` in the parent of `session_dir`,
/// not a file the gateway can rewrite. Every entry is attempted. Success clears
/// that file. Failure rewrites it with only the entries that failed, and leaves
/// `entries` empty only when that write succeeded. A failed rewrite does not
/// remove an earlier file: the journal written before ACEs were granted stays,
/// and the next session plan retries it. The caller must not remove
/// `session_dir` unless this returns `Ok`.
pub(crate) fn revoke_journal_for_session(
    entries: &mut Vec<bookclerk_sandbox::spawn::AclJournalEntry>,
    session_dir: &std::path::Path,
) -> std::result::Result<(), bookclerk_sandbox::SandboxError> {
    let mut pending = match read_pending_acl_journal(session_dir) {
        Ok(loaded) => loaded,
        Err(err) => {
            if err.kind() == std::io::ErrorKind::InvalidData {
                note_rejected_acl_journal(session_dir, &err);
            } else {
                tracing::warn!(
                    error = %err,
                    path = %session_dir.display(),
                    "could not read the pending ACL journal"
                );
            }
            return Err(bookclerk_sandbox::SandboxError::Backend {
                label: "appcontainer".into(),
                backend: "appcontainer",
                detail: format!("could not read the pending ACL journal: {err}"),
            });
        }
    };
    let caller = std::mem::take(entries);
    extend_unique_journal(&mut pending, caller.iter().cloned());
    if let Err(err) = validate_acl_journal(&pending) {
        *entries = caller;
        tracing::warn!(
            error = %err,
            path = %session_dir.display(),
            "rejected an ACL journal that is not a local AppContainer grant"
        );
        return Err(bookclerk_sandbox::SandboxError::Backend {
            label: "appcontainer".into(),
            backend: "appcontainer",
            detail: format!("rejected the ACL journal: {err}"),
        });
    }
    match bookclerk_sandbox::spawn::revoke_acl_journal_retain(&mut pending) {
        Ok(()) => {
            if let Err(err) = write_pending_acl_journal(session_dir, &[]) {
                tracing::warn!(
                    error = %err,
                    path = %session_dir.display(),
                    "could not remove the pending ACL journal after revoke"
                );
            }
            if let Err(err) = remove_owner_lock_file(session_dir) {
                tracing::warn!(
                    error = %err,
                    path = %session_dir.display(),
                    "could not remove the ACL journal owner lock after revoke"
                );
            }
            Ok(())
        }
        Err(err) => {
            if write_pending_acl_journal(session_dir, &pending).is_ok() {
                entries.clear();
            } else {
                match pending_acl_journal_path(session_dir) {
                    Ok(record) if record.is_file() => {
                        tracing::warn!(
                            error = %err,
                            path = %record.display(),
                            "ACL journal revoke failed and the suffix could not be written; the earlier record remains"
                        );
                    }
                    Ok(record) => {
                        tracing::error!(
                            error = %err,
                            path = %record.display(),
                            "ACL journal revoke failed and no pending record is on disk"
                        );
                    }
                    Err(path_err) => {
                        tracing::error!(
                            error = %err,
                            path = %session_dir.display(),
                            detail = %path_err,
                            "ACL journal revoke failed and no pending record is on disk"
                        );
                    }
                }
                *entries = pending;
            }
            Err(err)
        }
    }
}

/// Retry host journals left when revoke failed and the session directory was kept.
///
/// Scans `state_root/acl-journals/session-*.json` only. A file inside a session
/// directory is ignored: the gateway can write there, and those bytes are not
/// a revoke list. The sweep holds the owner lock until revoke and directory
/// removal finish, and skips a session whose lock is already held.
pub(crate) fn retry_abandoned_session_journals(state_root: &std::path::Path) {
    let journals = state_root.join(ACL_JOURNAL_DIR);
    if let Ok(read) = std::fs::read_dir(&journals) {
        for entry in read.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let name = entry.file_name();
            let Some(stem) = name.to_str().and_then(|name| name.strip_suffix(".json")) else {
                continue;
            };
            if !stem.starts_with("session-") || stem.contains('.') {
                continue;
            }
            let session_dir = state_root.join(stem);
            let owner = match JournalOwnerLock::try_take(&session_dir) {
                Ok(Some(owner)) => owner,
                Ok(None) => continue,
                Err(err) => {
                    tracing::warn!(
                        error = %err,
                        path = %session_dir.display(),
                        "could not lock an abandoned ACL journal; leaving it in place"
                    );
                    continue;
                }
            };
            let mut entries = Vec::new();
            if revoke_journal_for_session(&mut entries, &session_dir).is_ok() {
                match std::fs::remove_dir_all(&session_dir) {
                    Ok(()) => {}
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Err(err) => {
                        tracing::warn!(
                            error = %err,
                            path = %session_dir.display(),
                            "ACL journal revoked but the session directory could not be removed"
                        );
                    }
                }
                owner.delete_file();
            }
            drop(owner);
        }
    }
    remove_orphan_owner_locks(&journals);
}

fn remove_orphan_owner_locks(journals: &std::path::Path) {
    if !journals.is_dir() {
        return;
    }
    // Same lock `try_take` holds across open+`try_lock`. Without it, this
    // scan can unlink a lock another process has opened but not locked yet.
    let _sweep = match JournalSweepLock::acquire(journals) {
        Ok(sweep) => sweep,
        Err(err) => {
            tracing::warn!(
                error = %err,
                path = %journals.display(),
                "could not lock acl-journals before orphan lock cleanup"
            );
            return;
        }
    };
    let Ok(read) = std::fs::read_dir(journals) else {
        return;
    };
    for entry in read.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = entry.file_name();
        let Some(stem) = name.to_str().and_then(|name| name.strip_suffix(".lock")) else {
            continue;
        };
        if !stem.starts_with("session-") || stem.contains('.') {
            continue;
        }
        if journals.join(format!("{stem}.json")).is_file() {
            continue;
        }
        let Ok(file) = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .truncate(false)
            .open(&path)
        else {
            continue;
        };
        if fs4::FileExt::try_lock(&file).is_err() {
            continue;
        }
        let _ = std::fs::remove_file(&path);
        let _ = fs4::FileExt::unlock(&file);
    }
}

/// Retry abandoned journals for every plugin under `files_dir/plugin-state`.
///
/// Host startup calls this so a crash does not wait for the next spawn of the
/// same plugin. A live session's owner lock is left alone.
pub fn retry_abandoned_acl_journals(files_dir: &std::path::Path) {
    let root = files_dir.join(crate::jail::PLUGIN_STATE_DIR);
    let Ok(read) = std::fs::read_dir(&root) else {
        return;
    };
    for entry in read.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let is_link = entry
            .file_name()
            .to_str()
            .is_some_and(crate::LinkStateDir::is_leaf);
        if is_link {
            // A joined library's subtree holds one state root per plugin.
            for_each_subdir(&path, retry_abandoned_session_journals);
        } else {
            retry_abandoned_session_journals(&path);
        }
    }
}

/// Calls `visit` on every directory directly under `dir` (none when `dir`
/// cannot be read).
fn for_each_subdir(dir: &std::path::Path, mut visit: impl FnMut(&std::path::Path)) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in read.flatten() {
        let path = entry.path();
        if path.is_dir() {
            visit(&path);
        }
    }
}

/// Deletes the plugin state this install kept for a library it no longer
/// belongs to: `plugin-state/<link dir>/`, every plugin's `data`, `tmp`
/// and session directories in it.
///
/// Each plugin's state root goes through [`revoke_plugin_state_before_purge`]
/// first, so a Windows package-SID grant still journalled there is revoked
/// (or the purge refused) rather than left behind. Rejected journals are not
/// discarded. A missing subtree is not an error.
///
/// Call it only once no guest of that library is running.
///
/// # Arguments
///
/// * `files_dir` - This install's files directory.
/// * `link` - The joined library's state directory leaf.
///
/// # Errors
///
/// Returns a message naming every plugin whose journal refused the purge,
/// or saying the
/// subtree could not be deleted; whatever was not deleted stays in place,
/// and a later call retries it.
pub fn purge_link_plugin_state(
    files_dir: &std::path::Path,
    link: &crate::LinkStateDir,
) -> std::result::Result<(), String> {
    let dir = files_dir
        .join(crate::jail::PLUGIN_STATE_DIR)
        .join(link.as_str());
    if !dir.is_dir() {
        return Ok(());
    }
    let mut refused = Vec::new();
    for_each_subdir(&dir, |state_root| {
        if let Err(err) = revoke_plugin_state_before_purge(state_root, false) {
            refused.push(err);
        }
    });
    if !refused.is_empty() {
        return Err(refused.join("; "));
    }
    std::fs::remove_dir_all(&dir)
        .map_err(|err| format!("could not delete {}: {err}", dir.display()))
}

/// Revoke this plugin's journal before `--purge-state` deletes the directory.
///
/// `discard_rejected` deletes `session-*.json.rejected` with plugin state.
/// A readable journal that is still present is never discarded that way.
///
/// # Errors
///
/// Returns an error when a journal file is still present, when a live session
/// holds one, or when a rejected record remains and `discard_rejected` is
/// false. Purge then leaves plugin-state in place.
pub fn revoke_plugin_state_before_purge(
    state_root: &std::path::Path,
    discard_rejected: bool,
) -> std::result::Result<(), String> {
    retry_abandoned_session_journals(state_root);
    let mut retryable = false;
    for session_dir in pending_acl_journal_sessions(state_root) {
        match JournalOwnerLock::try_take(&session_dir) {
            Ok(None) => {
                return Err(format!(
                    "plugin state {} still has an ACL journal held by a live session ({}); stop that session before --purge-state",
                    state_root.display(),
                    session_dir.display()
                ));
            }
            Ok(Some(lock)) => {
                drop(lock);
                retryable = true;
            }
            Err(_) => retryable = true,
        }
    }
    if retryable {
        return Err(format!(
            "plugin state {} still has an ACL journal after revoke; --purge-state left it in place so the package SID grants can be retried",
            state_root.display()
        ));
    }
    if !discard_rejected {
        if let Some(rejected) = plugin_state_rejected_acl_journal(state_root) {
            return Err(format!(
                "plugin state {} has a rejected ACL journal at {}; --purge-state refused it. Pass --discard-acl-journals to delete it with plugin state. Discard does not revoke the package-SID ACEs in that file; read it and remove those ACEs by hand first (icacls <path> /remove *S-1-15-2-…)",
                state_root.display(),
                rejected.display()
            ));
        }
    }
    Ok(())
}

/// `session-*.json` that failed to parse or validate, renamed so sweeps skip it.
fn quarantine_rejected_acl_journal(
    session_dir: &std::path::Path,
) -> std::io::Result<std::path::PathBuf> {
    let paths = host_journal_paths(session_dir)?;
    let name = paths
        .journal
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "ACL journal file name is not UTF-8",
            )
        })?;
    let rejected = paths.journal.with_file_name(format!("{name}.rejected"));
    if rejected.exists() {
        std::fs::remove_file(&rejected)?;
    }
    std::fs::rename(&paths.journal, &rejected)?;
    Ok(rejected)
}

/// Rewrite the host journal with grants that revoke did not clear.
///
/// A readable on-disk record is merged in. An unreadable one is renamed to
/// `session-*.json.rejected` and is not the base of the rewrite: `kept` is
/// written as a new durable `session-*.json` so those grants stay recoverable.
#[cfg(any(windows, test))]
fn persist_unrevoked_acl_journal(
    dir: &std::path::Path,
    kept: Vec<bookclerk_sandbox::spawn::AclJournalEntry>,
) {
    let mut existing = match read_pending_acl_journal(dir) {
        Ok(existing) => existing,
        Err(err) if err.kind() == std::io::ErrorKind::InvalidData => {
            note_rejected_acl_journal(dir, &err);
            Vec::new()
        }
        Err(_) => return,
    };
    extend_unique_journal(&mut existing, kept);
    if existing.is_empty() {
        return;
    }
    if let Err(write_err) = write_pending_acl_journal(dir, &existing) {
        if pending_acl_journal_path(dir).is_ok_and(|path| path.is_file()) {
            tracing::warn!(
                error = %write_err,
                "could not refresh the ACL journal; the earlier record remains"
            );
        } else {
            tracing::error!(
                error = %write_err,
                "could not persist the ACL journal; package SID grants have no retry record"
            );
        }
    }
}

fn note_rejected_acl_journal(session_dir: &std::path::Path, err: &std::io::Error) {
    match quarantine_rejected_acl_journal(session_dir) {
        Ok(path) => tracing::error!(
            error = %err,
            path = %path.display(),
            "rejected ACL journal renamed aside so other recovery can continue; no revoke will run for this record, so its package-SID ACEs stay until an operator removes them"
        ),
        Err(rename_err) => tracing::error!(
            error = %err,
            rename_error = %rename_err,
            path = %session_dir.display(),
            "could not rename a rejected ACL journal"
        ),
    }
}

fn pending_acl_journal_sessions(state_root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let journals = state_root.join(ACL_JOURNAL_DIR);
    let Ok(read) = std::fs::read_dir(&journals) else {
        return Vec::new();
    };
    read.flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let stem = name.to_str().and_then(|name| name.strip_suffix(".json"))?;
            if stem.starts_with("session-") && !stem.contains('.') && entry.path().is_file() {
                Some(state_root.join(stem))
            } else {
                None
            }
        })
        .collect()
}

fn plugin_state_rejected_acl_journal(state_root: &std::path::Path) -> Option<std::path::PathBuf> {
    let journals = state_root.join(ACL_JOURNAL_DIR);
    let read = std::fs::read_dir(&journals).ok()?;
    for entry in read.flatten() {
        let name = entry.file_name();
        let Some(stem) = name
            .to_str()
            .and_then(|name| name.strip_suffix(".json.rejected"))
        else {
            continue;
        };
        if stem.starts_with("session-") && !stem.contains('.') && entry.path().is_file() {
            return Some(entry.path());
        }
    }
    None
}

/// Paths the jail will ACE, taken from the specs and profiles already built.
#[cfg(windows)]
fn build_acl_journal(jail: &GuestJail, plan: &crate::spawn_plan::SpawnPlan) -> AclJournal {
    let mut entries = Vec::new();
    if let (Start::Confined { spec, .. }, Some(session)) = (&jail.start, jail.appcontainer.as_ref())
    {
        entries.extend(bookclerk_sandbox::spawn::plan_acl_journal(
            spec,
            session.package_sid(),
            Some(plan.launcher.as_path()),
            &session.profile_directories(),
        ));
    }
    if let (Some(Start::Confined { spec, .. }), Some(session)) =
        (&jail.guest_start, jail.guest_appcontainer.as_ref())
    {
        entries.extend(bookclerk_sandbox::spawn::plan_acl_journal(
            spec,
            session.package_sid(),
            plan.native_backend.as_deref(),
            &session.profile_directories(),
        ));
    }
    AclJournal {
        entries,
        persist_dir: jail.session_dir.clone(),
        owner: None,
    }
}

/// Allowlisted host env plus `BOOKCLERK_PLUGIN_*`.
fn apply_common_env(cmd: &mut Command, plugin: &DiscoveredPlugin, id: &str) {
    cmd.current_dir(&plugin.root).env_clear();
    for (key, value) in std::env::vars_os() {
        if crate::rpc::plugin_env_allowed(&key.to_string_lossy()) {
            cmd.env(key, value);
        }
    }
    cmd.env("BOOKCLERK_PLUGIN_ID", id);
    cmd.env("BOOKCLERK_PLUGIN_ROOT", &plugin.root);
    cmd.env("BOOKCLERK_PLUGIN_TOML", plugin.root.join("plugin.toml"));
}

/// Hands a native guest the host's user-agent rule.
///
/// The guest owns its TLS, so the SDK HTTP client applies the rule: the
/// host's agent everywhere except the hosts the operator approved for the
/// guest's own agent (see [`bookclerk_plugin_sdk::USER_AGENT_ENV`]).
///
/// # Arguments
///
/// * `cmd` - Guest command, after `env_clear`.
/// * `grant` - Effective grant for this spawn.
fn apply_user_agent_env(cmd: &mut Command, grant: &PluginGrant) {
    let policy = grant.egress_policy();
    cmd.env(
        bookclerk_plugin_sdk::USER_AGENT_ENV,
        policy.effective_user_agent(),
    );
    cmd.env(
        bookclerk_plugin_sdk::OWN_USER_AGENT_HOSTS_ENV,
        // The list is comma-separated, so a host holding a comma (never
        // approved; manifests refuse it) is left out rather than split.
        policy
            .own_user_agent_hosts
            .iter()
            .filter(|host| !host.contains(','))
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(","),
    );
}

fn apply_temp_and_home(cmd: &mut Command, tmp: &std::path::Path, home: &std::path::Path) {
    for key in ["TMPDIR", "TEMP", "TMP"] {
        cmd.env(key, tmp);
    }
    cmd.env("HOME", home);
}

/// 32 random bytes the guest must write before the proxy mux starts.
fn channel_ident_requested(value: Option<&str>) -> bool {
    matches!(value, Some("1") | Some("true"))
}

/// Write a unique tag for this session when the test env is set.
fn prepare_channel_tag(session_dir: &std::path::Path) -> Result<Option<String>> {
    write_channel_tag(
        session_dir,
        channel_ident_requested(std::env::var(TEST_CHANNEL_IDENT_ENV).ok().as_deref()),
    )
}

fn write_channel_tag(session_dir: &std::path::Path, enabled: bool) -> Result<Option<String>> {
    if !enabled {
        return Ok(None);
    }
    let tag = format!("ch-{}", uuid::Uuid::new_v4().simple());
    std::fs::write(session_dir.join(TEST_CHANNEL_TAG_FILE), &tag)
        .map_err(|err| PluginError::message(format!("could not record the channel tag: {err}")))?;
    Ok(Some(tag))
}

fn new_session_challenge() -> [u8; bookclerk_plugin_sdk::SESSION_CHALLENGE_LEN] {
    let mut out = [0u8; bookclerk_plugin_sdk::SESSION_CHALLENGE_LEN];
    let first = uuid::Uuid::new_v4();
    let second = uuid::Uuid::new_v4();
    out[..16].copy_from_slice(first.as_bytes());
    out[16..].copy_from_slice(second.as_bytes());
    out
}

/// Points a guest whose jail holds a graphics card at its own cache folder
/// and at the card's driver ([`crate::gpu::guest_env`]).
fn apply_gpu_env(cmd: &mut Command, start: &Start, data: &std::path::Path) {
    if let Start::Confined { spec, .. } = start {
        if spec.gpu.is_some() {
            for (key, value) in crate::gpu::guest_env(data) {
                cmd.env(key, value);
            }
        }
    }
}

fn apply_spec_env(cmd: &mut Command, start: &Start) -> Result<()> {
    if let Start::Confined { spec, .. } = start {
        cmd.env(
            bookclerk_sandbox::SPEC_ENV,
            serde_json::to_string(spec.as_ref()).map_err(|err| {
                PluginError::message(format!("could not encode the jail spec: {err}"))
            })?,
        );
    }
    Ok(())
}

#[cfg(unix)]
fn inherit_unix_gateway(cmd: &mut Command, rpc: &DuplexLink) {
    let rpc_fd = rpc.as_raw_fd();
    unsafe {
        cmd.pre_exec(move || {
            bookclerk_sandbox::inherit_fd_at(rpc_fd, GATEWAY_RPC_FD)?;
            if rpc_fd != GATEWAY_RPC_FD {
                libc::close(rpc_fd);
            }
            Ok(())
        });
    }
    cmd.env(GATEWAY_GUEST_RPC_ENV, format!("fd:{GATEWAY_RPC_FD}"));
}

/// Serve the guest CONNECT mux in this process.
///
/// `link` is the host end of the inherited proxy. The guest holds the other
/// end. Dialing here reaches host loopback; the gateway AppContainer cannot.
#[cfg(unix)]
fn serve_host_socket_proxy(
    link: DuplexLink,
    policy: impl Into<bookclerk_workerd::socket_proxy::LinkPolicy>,
    fence: Arc<AtomicBool>,
    challenge: [u8; bookclerk_plugin_sdk::SESSION_CHALLENGE_LEN],
    channel_tag: Option<&str>,
) -> Result<bookclerk_workerd::socket_proxy::ProxyServer> {
    use std::os::unix::net::UnixStream;
    let std_stream = UnixStream::from(link.into_owned_fd());
    std_stream
        .set_nonblocking(true)
        .map_err(|err| PluginError::message(format!("host socket proxy nonblocking: {err}")))?;
    let stream = tokio::net::UnixStream::from_std(std_stream)
        .map_err(|err| PluginError::message(format!("host socket proxy wrap: {err}")))?;
    let started = match channel_tag {
        Some(tag) => bookclerk_workerd::socket_proxy::spawn_link_with_challenge_tag(
            stream, policy, fence, challenge, tag,
        ),
        None => bookclerk_workerd::socket_proxy::spawn_link_with_challenge(
            stream, policy, fence, challenge,
        ),
    };
    started.map_err(|err| PluginError::message(format!("host socket proxy failed to start: {err}")))
}

/// Serve the guest CONNECT mux on two unidirectional overlapped pipes.
#[cfg(windows)]
#[allow(unsafe_code)] // NamedPipeClient::from_raw_handle takes the inherited pipe.
fn serve_host_socket_proxy(
    read: DuplexHalf,
    write: DuplexHalf,
    policy: impl Into<bookclerk_workerd::socket_proxy::LinkPolicy>,
    fence: Arc<AtomicBool>,
    challenge: [u8; bookclerk_plugin_sdk::SESSION_CHALLENGE_LEN],
    channel_tag: Option<&str>,
) -> Result<bookclerk_workerd::socket_proxy::ProxyServer> {
    use std::os::windows::io::IntoRawHandle;
    let read = unsafe {
        tokio::net::windows::named_pipe::NamedPipeClient::from_raw_handle(
            read.into_owned_handle().into_raw_handle(),
        )
    }
    .map_err(|err| PluginError::message(format!("host proxy read pipe: {err}")))?;
    let write = unsafe {
        tokio::net::windows::named_pipe::NamedPipeClient::from_raw_handle(
            write.into_owned_handle().into_raw_handle(),
        )
    }
    .map_err(|err| PluginError::message(format!("host proxy write pipe: {err}")))?;
    let started = match channel_tag {
        Some(tag) => bookclerk_workerd::socket_proxy::spawn_halves_with_challenge_tag(
            read, write, policy, fence, challenge, tag,
        ),
        None => bookclerk_workerd::socket_proxy::spawn_halves_with_challenge(
            read, write, policy, fence, challenge,
        ),
    };
    started.map_err(|err| PluginError::message(format!("host socket proxy failed to start: {err}")))
}

#[cfg(unix)]
fn inherit_unix_guest(cmd: &mut Command, rpc: DuplexLink, proxy: &DuplexLink) -> Result<()> {
    let rpc_in = rpc
        .try_clone()
        .map_err(|err| PluginError::message(format!("clone guest RPC end: {err}")))?;
    cmd.stdin(Stdio::from(rpc_in.into_owned_fd()));
    cmd.stdout(Stdio::from(rpc.into_owned_fd()));
    let proxy_fd = proxy.as_raw_fd();
    let extra_fd = injected_unix_fd()?;
    if extra_fd == Some(proxy_fd) {
        return Err(PluginError::message(
            "test extra endpoint fd is the configured proxy socket",
        ));
    }
    unsafe {
        cmd.pre_exec(move || {
            inherit_guest_proxy_and_extra(proxy_fd, extra_fd)?;
            Ok(())
        });
    }
    cmd.env(SOCKET_PROXY_ENV, format!("fd:{GUEST_PROXY_FD}"));
    if matches!(observe_kind()?, ObserveKind::Slot) {
        cmd.env(
            bookclerk_plugin_sdk::TEST_EXTRA_CANDIDATE_ENV,
            format!("fd:{}", bookclerk_sandbox::TEST_EXTRA_ENDPOINT_FD),
        );
    }
    if extra_fd.is_some() {
        cmd.env(
            bookclerk_plugin_sdk::TEST_EXTRA_ENDPOINT_ENV,
            format!("fd:{}", bookclerk_sandbox::TEST_EXTRA_ENDPOINT_FD),
        );
    }
    Ok(())
}

/// `fd:<n>` from [`TEST_INJECT_EXTRA_ENDPOINT_ENV`], or `None` when unset.
///
/// A Windows `handle:` value and a descriptor below 3 are errors. The number
/// may equal the guest proxy slot: [`inherit_guest_proxy_and_extra`] copies
/// the socket before that slot is overwritten. The same descriptor as the
/// configured proxy is rejected later. Production leaves the variable unset.
#[cfg(unix)]
fn injected_unix_fd() -> Result<Option<i32>> {
    match std::env::var(TEST_INJECT_EXTRA_ENDPOINT_ENV) {
        Ok(value) => parse_injected_unix_fd(&value),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(err) => Err(PluginError::message(format!(
            "could not read {TEST_INJECT_EXTRA_ENDPOINT_ENV}: {err}"
        ))),
    }
}

/// Parse a Unix inject spec. Empty is "do not inject".
#[cfg(any(unix, test))]
fn parse_injected_unix_fd(value: &str) -> Result<Option<i32>> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    let Some(rest) = value.strip_prefix("fd:") else {
        return Err(PluginError::message(format!(
            "{TEST_INJECT_EXTRA_ENDPOINT_ENV} must be fd:<n> on unix"
        )));
    };
    let fd: i32 = rest.trim().parse().map_err(|_| {
        PluginError::message(format!(
            "{TEST_INJECT_EXTRA_ENDPOINT_ENV} has no file descriptor"
        ))
    })?;
    if fd < 3 {
        return Err(PluginError::message(format!(
            "{TEST_INJECT_EXTRA_ENDPOINT_ENV} fd {fd} collides with stdio"
        )));
    }
    Ok(Some(fd))
}

/// Place the proxy at `proxy_slot` and, when set, the extra socket at `extra_slot`.
///
/// Both objects are copied above the slots first. A source whose number is the
/// proxy slot is therefore still the extra socket after the proxy move.
#[cfg(unix)]
fn inherit_guest_proxy_and_extra(
    proxy_fd: std::os::fd::RawFd,
    extra_fd: Option<std::os::fd::RawFd>,
) -> std::io::Result<()> {
    inherit_mapped_fds(
        proxy_fd,
        GUEST_PROXY_FD,
        extra_fd,
        bookclerk_sandbox::TEST_EXTRA_ENDPOINT_FD,
    )
}

/// Copy `proxy_fd` onto `proxy_slot` and optional `extra_fd` onto `extra_slot`.
#[cfg(unix)]
fn inherit_mapped_fds(
    proxy_fd: std::os::fd::RawFd,
    proxy_slot: std::os::fd::RawFd,
    extra_fd: Option<std::os::fd::RawFd>,
    extra_slot: std::os::fd::RawFd,
) -> std::io::Result<()> {
    if extra_fd == Some(proxy_fd) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "extra fd is the proxy fd",
        ));
    }
    if proxy_slot == extra_slot {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "proxy slot and extra slot are the same descriptor",
        ));
    }
    let floor = proxy_slot.max(extra_slot).saturating_add(1);
    let proxy_copy = dup_cloexec_at_least(proxy_fd, floor)?;
    let extra_copy = match extra_fd {
        Some(src) => match dup_cloexec_at_least(src, floor) {
            Ok(copy) => Some(copy),
            Err(err) => {
                unsafe { libc::close(proxy_copy) };
                return Err(err);
            }
        },
        None => None,
    };
    let installed: std::io::Result<()> = (|| {
        bookclerk_sandbox::inherit_fd_at(proxy_copy, proxy_slot)?;
        if let Some(copy) = extra_copy {
            bookclerk_sandbox::inherit_fd_at(copy, extra_slot)?;
        }
        Ok(())
    })();
    unsafe { libc::close(proxy_copy) };
    if let Some(copy) = extra_copy {
        unsafe { libc::close(copy) };
    }
    installed?;
    close_unless_installed(proxy_fd, proxy_slot, extra_slot, extra_fd.is_some());
    if let Some(src) = extra_fd {
        close_unless_installed(src, proxy_slot, extra_slot, true);
    }
    Ok(())
}

/// Duplicate `fd` at or above `min`, with `FD_CLOEXEC` set on the copy.
#[cfg(unix)]
fn dup_cloexec_at_least(
    fd: std::os::fd::RawFd,
    min: std::os::fd::RawFd,
) -> std::io::Result<std::os::fd::RawFd> {
    let start = min.max(3);
    let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, start) };
    if copy < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(copy)
    }
}

/// Close a pre-move descriptor that is not one of the installed slots.
#[cfg(unix)]
fn close_unless_installed(
    fd: std::os::fd::RawFd,
    proxy_slot: std::os::fd::RawFd,
    extra_slot: std::os::fd::RawFd,
    extra_live: bool,
) {
    if fd == proxy_slot || (extra_live && fd == extra_slot) {
        return;
    }
    unsafe { libc::close(fd) };
}

/// `handle:<read>,handle:<write>` from [`TEST_INJECT_EXTRA_ENDPOINT_ENV`].
///
/// Empty is "do not inject". A Unix `fd:` value, a missing half, or the same
/// handle twice is an error.
#[cfg(any(windows, test))]
fn parse_injected_handle_pair(value: &str) -> Result<Option<(u64, u64)>> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    let Some((read, write)) = value.split_once(',') else {
        return Err(PluginError::message(format!(
            "{TEST_INJECT_EXTRA_ENDPOINT_ENV} must be handle:<read>,handle:<write>"
        )));
    };
    let read = parse_handle_token(read)?;
    let write = parse_handle_token(write)?;
    if read == write {
        return Err(PluginError::message(format!(
            "{TEST_INJECT_EXTRA_ENDPOINT_ENV} read and write handles are the same value"
        )));
    }
    Ok(Some((read, write)))
}

/// One `handle:<n>` token.
#[cfg(any(windows, test))]
fn parse_handle_token(token: &str) -> Result<u64> {
    let Some(rest) = token.trim().strip_prefix("handle:") else {
        return Err(PluginError::message(format!(
            "{TEST_INJECT_EXTRA_ENDPOINT_ENV} must be handle:<read>,handle:<write>"
        )));
    };
    rest.trim().parse().map_err(|_| {
        PluginError::message(format!(
            "{TEST_INJECT_EXTRA_ENDPOINT_ENV} has no handle value"
        ))
    })
}

/// Guest pipe ends in this process, when the test inject env is set.
#[cfg(windows)]
fn injected_windows_handles() -> Result<Option<(u64, u64)>> {
    match std::env::var(TEST_INJECT_EXTRA_ENDPOINT_ENV) {
        Ok(value) => parse_injected_handle_pair(&value),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(err) => Err(PluginError::message(format!(
            "could not read {TEST_INJECT_EXTRA_ENDPOINT_ENV}: {err}"
        ))),
    }
}

/// Whether the host asked the guest to classify a known candidate slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ObserveKind {
    /// No candidate metadata. The guest must report `not-run`.
    Off,
    /// Publish the fixed Unix slot, or the injected Windows handles.
    Slot,
    /// Windows candidate handles in this process. Do not transfer them unless
    /// [`TEST_INJECT_EXTRA_ENDPOINT_ENV`] names the same pair.
    #[cfg(windows)]
    Handles(u64, u64),
}

/// Parse [`TEST_OBSERVE_EXTRA_ENDPOINT_ENV`].
fn parse_observe_request(value: Option<&str>) -> Result<ObserveKind> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(ObserveKind::Off);
    };
    if value == "1" || value == "true" {
        return Ok(ObserveKind::Slot);
    }
    parse_observe_platform(value)
}

/// Observation metadata is not implemented on this platform.
#[cfg(not(any(unix, windows)))]
fn parse_observe_platform(value: &str) -> Result<ObserveKind> {
    Err(PluginError::message(format!(
        "{TEST_OBSERVE_EXTRA_ENDPOINT_ENV} is not supported on this platform, got {value}"
    )))
}

/// Unix observation metadata is the fixed slot, not a handle spec.
#[cfg(unix)]
fn parse_observe_platform(value: &str) -> Result<ObserveKind> {
    Err(PluginError::message(format!(
        "{TEST_OBSERVE_EXTRA_ENDPOINT_ENV} must be 1 on unix, got {value}"
    )))
}

/// Windows may name the candidate handles without transferring them.
#[cfg(windows)]
fn parse_observe_platform(value: &str) -> Result<ObserveKind> {
    match parse_injected_handle_pair(value)? {
        Some((read, write)) => Ok(ObserveKind::Handles(read, write)),
        None => Err(PluginError::message(format!(
            "{TEST_OBSERVE_EXTRA_ENDPOINT_ENV} must be 1 or handle:<read>,handle:<write>"
        ))),
    }
}

/// Host observation request. Unset is [`ObserveKind::Off`].
fn observe_kind() -> Result<ObserveKind> {
    match std::env::var(TEST_OBSERVE_EXTRA_ENDPOINT_ENV) {
        Ok(value) => parse_observe_request(Some(&value)),
        Err(std::env::VarError::NotPresent) => Ok(ObserveKind::Off),
        Err(err) => Err(PluginError::message(format!(
            "could not read {TEST_OBSERVE_EXTRA_ENDPOINT_ENV}: {err}"
        ))),
    }
}

/// How a Windows test extra endpoint is duplicated into the jail.
#[cfg(windows)]
struct WindowsExtraPlan {
    /// Guest pipe ends in this process.
    read: u64,
    write: u64,
    /// Keep duplicating until the jail value is outside the loader's range.
    raise: bool,
    /// Place the duplicates on the guest inherit list.
    transfer: bool,
    /// Publish candidate metadata for those jail values.
    candidate: bool,
}

/// Separate transfer permission from candidate metadata.
#[cfg(windows)]
fn windows_extra_plan() -> Result<Option<WindowsExtraPlan>> {
    let inject = injected_windows_handles()?;
    let observe = observe_kind()?;
    match (inject, observe) {
        (None, ObserveKind::Off) => Ok(None),
        (None, ObserveKind::Slot) => Err(PluginError::message(format!(
            "{TEST_OBSERVE_EXTRA_ENDPOINT_ENV} is 1 but {TEST_INJECT_EXTRA_ENDPOINT_ENV} is unset; \
             Windows observation needs handle:<read>,handle:<write>"
        ))),
        (Some((read, write)), ObserveKind::Off) => Ok(Some(WindowsExtraPlan {
            read,
            write,
            raise: false,
            transfer: true,
            candidate: false,
        })),
        (Some((read, write)), ObserveKind::Slot) => Ok(Some(WindowsExtraPlan {
            read,
            write,
            raise: false,
            transfer: true,
            candidate: true,
        })),
        (Some((read, write)), ObserveKind::Handles(observed_read, observed_write)) => {
            if (read, write) != (observed_read, observed_write) {
                return Err(PluginError::message(
                    "observation metadata names a different endpoint than the transfer",
                ));
            }
            Ok(Some(WindowsExtraPlan {
                read,
                write,
                raise: false,
                transfer: true,
                candidate: true,
            }))
        }
        (None, ObserveKind::Handles(read, write)) => Ok(Some(WindowsExtraPlan {
            read,
            write,
            raise: true,
            transfer: false,
            candidate: true,
        })),
    }
}

/// `DuplicateHandle` source from a numeric handle in this process.
#[cfg(windows)]
fn raw_handle_from_u64(value: u64) -> std::os::windows::io::RawHandle {
    value as usize as std::os::windows::io::RawHandle
}

#[cfg(windows)]
async fn windows_handoff_gateway(
    child: &mut Child,
    rpc_read: &DuplexHalf,
    rpc_write: &DuplexHalf,
) -> Result<()> {
    let target = process_handle(child)?;
    // Read half is guest → gateway. Write half is gateway → guest.
    // The CONNECT mux stays in the host; this jail only receives guest RPC.
    let rpc_read_h = bookclerk_sandbox::duplicate_handle_into(rpc_read.as_raw_handle(), target)
        .map_err(|err| PluginError::message(format!("DuplicateHandle gateway RPC read: {err}")))?;
    let rpc_write_h = bookclerk_sandbox::duplicate_handle_into(rpc_write.as_raw_handle(), target)
        .map_err(|err| {
        PluginError::message(format!("DuplicateHandle gateway RPC write: {err}"))
    })?;
    let handoff = JailHandoff {
        v: JailHandoff::VERSION,
        stdin: None,
        stdout: None,
        extra: vec![
            JailHandoffExtra::inherited(GATEWAY_GUEST_RPC_ENV, rpc_read_h),
            JailHandoffExtra::inherited(GATEWAY_GUEST_RPC_WRITE_ENV, rpc_write_h),
        ],
    };
    write_handoff_line(child, &handoff).await
}

#[cfg(windows)]
async fn windows_handoff_guest(
    child: &mut Child,
    rpc_stdin: &DuplexHalf,
    rpc_stdout: &DuplexHalf,
    proxy_read: &DuplexHalf,
    proxy_write: &DuplexHalf,
) -> Result<()> {
    // Build the handoff before any await. A raw process handle held across
    // `.await` makes this future `!Send`.
    let handoff = guest_jail_handoff(child, rpc_stdin, rpc_stdout, proxy_read, proxy_write)?;
    write_handoff_line(child, &handoff).await?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.shutdown().await;
    }
    Ok(())
}

/// Duplicate guest handles into the jail. Sync so the process handle is not
/// captured by the spawn future.
#[cfg(windows)]
fn guest_jail_handoff(
    child: &Child,
    rpc_stdin: &DuplexHalf,
    rpc_stdout: &DuplexHalf,
    proxy_read: &DuplexHalf,
    proxy_write: &DuplexHalf,
) -> Result<JailHandoff> {
    let target = process_handle(child)?;
    // Separate pipes. Duplicating one duplex end for both stdio handles lets a
    // synchronous read lock the write, and the inherit list also rejects a
    // repeated handle value.
    let rpc_in = bookclerk_sandbox::duplicate_handle_into(rpc_stdin.as_raw_handle(), target)
        .map_err(|err| PluginError::message(format!("DuplicateHandle guest RPC stdin: {err}")))?;
    let rpc_out = bookclerk_sandbox::duplicate_handle_into(rpc_stdout.as_raw_handle(), target)
        .map_err(|err| PluginError::message(format!("DuplicateHandle guest RPC stdout: {err}")))?;
    let proxy_read_h = bookclerk_sandbox::duplicate_handle_into(proxy_read.as_raw_handle(), target)
        .map_err(|err| PluginError::message(format!("DuplicateHandle guest proxy read: {err}")))?;
    let proxy_write_h =
        bookclerk_sandbox::duplicate_handle_into(proxy_write.as_raw_handle(), target).map_err(
            |err| PluginError::message(format!("DuplicateHandle guest proxy write: {err}")),
        )?;
    let mut extra = vec![
        JailHandoffExtra::inherited(SOCKET_PROXY_ENV, proxy_read_h),
        JailHandoffExtra::inherited(bookclerk_sandbox::SOCKET_PROXY_WRITE_ENV, proxy_write_h),
    ];
    if let Some(plan) = windows_extra_plan()? {
        let WindowsExtraPlan {
            read,
            write,
            raise,
            transfer,
            candidate,
        } = plan;
        let duplicate = |value: u64, what: &str| {
            let raw = raw_handle_from_u64(value);
            let duplicated = if raise {
                bookclerk_sandbox::duplicate_handle_into_at_least(raw, target, 0x4000)
            } else {
                bookclerk_sandbox::duplicate_handle_into(raw, target)
            };
            duplicated.map_err(|err| {
                PluginError::message(format!("DuplicateHandle test extra {what}: {err}"))
            })
        };
        let read_h = duplicate(read, "read")?;
        let write_h = duplicate(write, "write")?;
        if transfer {
            extra.push(JailHandoffExtra::inherited(
                bookclerk_plugin_sdk::TEST_EXTRA_ENDPOINT_ENV,
                read_h,
            ));
            extra.push(JailHandoffExtra::inherited(
                bookclerk_plugin_sdk::TEST_EXTRA_ENDPOINT_WRITE_ENV,
                write_h,
            ));
        }
        if candidate {
            extra.push(JailHandoffExtra::named_only(
                bookclerk_plugin_sdk::TEST_EXTRA_CANDIDATE_ENV,
                read_h,
            ));
            extra.push(JailHandoffExtra::named_only(
                bookclerk_plugin_sdk::TEST_EXTRA_CANDIDATE_WRITE_ENV,
                write_h,
            ));
        }
    }
    Ok(JailHandoff {
        v: JailHandoff::VERSION,
        stdin: Some(rpc_in),
        stdout: Some(rpc_out),
        extra,
    })
}

#[cfg(windows)]
async fn write_handoff_line(child: &mut Child, handoff: &JailHandoff) -> Result<()> {
    let line = handoff
        .to_line()
        .map_err(|err| PluginError::message(format!("encode jail handoff: {err}")))?;
    let stdin = child
        .stdin
        .as_mut()
        .ok_or_else(|| PluginError::message("jail stdin missing for handoff"))?;
    write_all_noted(stdin, line.as_bytes(), "handoff write").await?;
    write_all_noted(stdin, b"\n", "handoff newline").await?;
    wait_noted(stdin.flush(), "handoff flush")
        .await
        .map_err(|err| PluginError::message(format!("flush jail handoff: {err}")))?;
    Ok(())
}

/// Poll `write` until it finishes, logging every 15s so a full pipe is visible.
#[cfg(windows)]
async fn write_all_noted(
    stdin: &mut tokio::process::ChildStdin,
    bytes: &[u8],
    stage: &str,
) -> Result<()> {
    let write = stdin.write_all(bytes);
    wait_noted(write, stage)
        .await
        .map_err(|err| PluginError::message(format!("{stage}: {err}")))
}

/// Drive `fut` and record `stage still waiting` while it is pending.
#[cfg(windows)]
async fn wait_noted<F, T>(fut: F, stage: &str) -> std::io::Result<T>
where
    F: std::future::Future<Output = std::io::Result<T>>,
{
    let mut fut = std::pin::pin!(fut);
    let started = tokio::time::Instant::now();
    loop {
        tokio::select! {
            result = fut.as_mut() => return result,
            () = tokio::time::sleep(std::time::Duration::from_secs(15)) => {
                note_spawn_stage(&format!(
                    "{stage} still waiting elapsed_ms={}",
                    started.elapsed().as_millis()
                ));
            }
        }
    }
}

#[cfg(windows)]
fn assign_job(job: &bookclerk_sandbox::SessionJob, child: &Child) -> Result<()> {
    job.assign(process_handle(child)?)
        .map_err(|err| PluginError::message(format!("AssignProcessToJobObject: {err}")))
}

#[cfg(windows)]
fn process_handle(child: &Child) -> Result<std::os::windows::io::RawHandle> {
    child
        .raw_handle()
        .ok_or_else(|| PluginError::message("jail process handle is gone"))
}

#[cfg(windows)]
type WindowsSessionJob = bookclerk_sandbox::SessionJob;
#[cfg(not(windows))]
type WindowsSessionJob = ();

/// Why creating the outer Windows session Job failed.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OuterJobFailure {
    /// The kernel does not implement the Job feature that was requested.
    Unsupported,
    /// Create or configure failed for a reason other than missing support.
    Failed,
}

/// What the host does with an outer-Job outcome.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OuterJobDecision {
    /// Job exists and siblings may be assigned to it.
    Present,
    /// Best-effort / off continued and recorded that there is no outer Job.
    AbsentUnsupported,
    /// Required, or a failure that is not an explicit lack of support.
    FailClosed,
}

/// Required isolation fails closed. Best-effort may continue only when the
/// missing piece is explicitly unsupported.
#[cfg_attr(not(windows), allow(dead_code))]
fn decide_outer_job(
    isolation: bookclerk_config::Isolation,
    failure: Option<OuterJobFailure>,
) -> OuterJobDecision {
    match failure {
        None => OuterJobDecision::Present,
        Some(OuterJobFailure::Unsupported)
            if matches!(
                isolation,
                bookclerk_config::Isolation::BestEffort | bookclerk_config::Isolation::Off
            ) =>
        {
            OuterJobDecision::AbsentUnsupported
        }
        Some(_) => OuterJobDecision::FailClosed,
    }
}

/// Create the outer session Job, or fail before either sibling starts.
#[cfg(windows)]
fn prepare_windows_session_job(
    jail: &GuestJail,
    runtime: crate::GuestRuntimeKind,
) -> Result<Option<bookclerk_sandbox::SessionJob>> {
    let limits = crate::jail::windows_outer_job_limits(jail.session_limits, runtime);
    match bookclerk_sandbox::SessionJob::create(&limits) {
        Ok(job) => Ok(Some(job)),
        Err(err) => {
            let failure = if err.kind() == std::io::ErrorKind::Unsupported {
                OuterJobFailure::Unsupported
            } else {
                OuterJobFailure::Failed
            };
            match decide_outer_job(jail.isolation, Some(failure)) {
                OuterJobDecision::Present => Err(PluginError::message(
                    "outer session Job decision was Present after a create failure",
                )),
                OuterJobDecision::AbsentUnsupported => {
                    tracing::warn!(
                        isolation = jail.isolation.as_str(),
                        error = %err,
                        "outer session Job is unsupported; continuing with no outer job"
                    );
                    Ok(None)
                }
                OuterJobDecision::FailClosed => Err(PluginError::message(format!(
                    "could not create the outer session Job ({err}); no sibling was started"
                ))),
            }
        }
    }
}

/// Keys the host must never place on the native sibling.
#[cfg(test)]
fn guest_env_forbidden_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    upper.starts_with("BOOKCLERK_WORKERD_GRANT_")
        || upper.starts_with("BOOKCLERK_JAIL_")
        || upper == GATEWAY_GUEST_RPC_ENV
        || upper == GATEWAY_GUEST_RPC_WRITE_ENV
        || upper == GATEWAY_PROXY_ENV
        || upper == bookclerk_sandbox::GATEWAY_PROXY_WRITE_ENV
        || upper == bookclerk_sandbox::WORKERD_EGRESS_ENV
        || upper == bookclerk_sandbox::WORKERD_EGRESS_WRITE_ENV
        || upper == WORKERD_STATE_DIR_ENV
        || upper == "BOOKCLERK_NATIVE_BACKEND"
        || upper == "BOOKCLERK_NESTED_NATIVE_JAIL"
        || upper == "BOOKCLERK_NESTED_JAIL_ENFORCEMENT"
        || upper == "BOOKCLERK_NESTED_AC_PROFILE"
        || upper == "BOOKCLERK_NESTED_AC_SID"
}

/// Guest environment keys after the host allowlist + curated bootstrap.
///
/// Used by the env-contract unit test. `extra` is applied last (sqlite / S3).
#[cfg(test)]
fn curated_guest_env_keys(extra: &[(&str, OsString)]) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy().into_owned();
        if crate::rpc::plugin_env_allowed(&name) {
            keys.insert(name);
        }
    }
    for key in [
        "BOOKCLERK_PLUGIN_ID",
        "BOOKCLERK_PLUGIN_ROOT",
        "BOOKCLERK_PLUGIN_TOML",
        "HOME",
        "TMPDIR",
        "TEMP",
        "TMP",
        SOCKET_PROXY_ENV,
    ] {
        keys.insert(key.to_string());
    }
    for (key, _) in extra {
        keys.insert((*key).to_string());
    }
    keys.retain(|k| !guest_env_forbidden_key(k));
    keys
}

/// Lines of guest stderr retained for spawn/describe failure messages.
const STDERR_TAIL_LINES: usize = 40;
/// Bytes kept from one guest stderr line, including the sibling tag.
const STDERR_TAIL_LINE_BYTES: usize = 512;
/// Bytes kept across the per-session tail. Entry count is not the budget.
const STDERR_TAIL_TOTAL_BYTES: usize = 8 * 1024;
/// Marker appended when a guest line is longer than the cap.
const STDERR_TRUNCATED: &str = "[truncated]";

/// Re-emits each guest stderr line through tracing so `bookclerkd` JSON logs
/// stay structured. ANSI from guest formatters is stripped so JSON
/// does not encode CSI as `\u001b`. A byte-capped per-session tail keeps
/// panic text. Untrusted guest text is not copied into the process-wide
/// stage ring. Gateway lines that our jail already marked `bookclerk-spawn:`
/// are the exception: they are host diagnostics and stay in that ring.
///
/// Each line goes under the guest call that wrote it when `calls` can tell
/// (see [`crate::call_scope`]), so it lands in the trace of the work that
/// made the call; otherwise it stays in the process's own `plugin.output`
/// trace.
fn forward_guest_stderr(
    plugin: String,
    tag: &'static str,
    stderr: ChildStderr,
    tail: Arc<Mutex<VecDeque<String>>>,
    calls: crate::call_scope::CallScope,
) {
    // Detached: the process outlives the step that started it, so lines
    // that belong to no call share one trace of their own.
    let span = bookclerk_config::root_span!("plugin.output", plugin = %plugin, stream = tag);
    bookclerk_config::task::spawn_detached(
        async move {
            drain_guest_stderr(&plugin, tag, stderr, tail.as_ref(), &calls).await;
        }
        .instrument(span),
    );
}

/// Read guest stderr in capped chunks until EOF.
///
/// `BufReader::lines` would allocate the whole line before a newline. This
/// keeps at most [`STDERR_TAIL_LINE_BYTES`] of each line and still reads the
/// rest so a noisy sibling cannot stall the pipe.
async fn drain_guest_stderr<R>(
    plugin: &str,
    tag: &str,
    reader: R,
    tail: &Mutex<VecDeque<String>>,
    calls: &crate::call_scope::CallScope,
) where
    R: AsyncRead + Unpin,
{
    let mut reader = GuestLineReader::new(reader);
    while let Ok(Some(line)) = reader.next_line().await {
        let line = bookclerk_config::strip_ansi_escapes(&line);
        if line.is_empty() {
            continue;
        }
        if tag == "gateway" && line.contains("bookclerk-spawn:") {
            let _ = push_stage(&format!("[{tag}] {line}"));
        }
        push_stderr_tail(tail, &format!("[{tag}] {line}"));
        match calls.route() {
            crate::call_scope::Route::Call(span) => {
                span.in_scope(|| emit_guest_stderr_record(plugin, tag, &line));
            }
            crate::call_scope::Route::Ambiguous(trace_ids) => {
                let span = tracing::debug_span!(
                    "plugin.output.ambiguous",
                    in_flight_trace_ids = %trace_ids.join(",")
                );
                span.in_scope(|| emit_guest_stderr_record(plugin, tag, &line));
            }
            crate::call_scope::Route::Process => emit_guest_stderr_record(plugin, tag, &line),
        }
    }
}

/// Relays one helper or guest stderr line into the host's log at the level
/// the line names (capped at WARN, see [`bookclerk_config::parse_relayed_line`]),
/// without the line's own timestamp and level. The host's field is
/// `guest_ref`, since the line itself often carries a `plugin=` field.
fn emit_guest_stderr_record(plugin: &str, tag: &str, line: &str) {
    let line = truncate_utf8(line, STDERR_TAIL_LINE_BYTES);
    let relayed = bookclerk_config::parse_relayed_line(line);
    let text = relayed.text;
    match relayed.level {
        bookclerk_config::RelayedLevel::Trace => {
            tracing::trace!(target: "bookclerk::spawn", guest_ref = plugin, sibling = tag, "{text}");
        }
        bookclerk_config::RelayedLevel::Debug => {
            tracing::debug!(target: "bookclerk::spawn", guest_ref = plugin, sibling = tag, "{text}");
        }
        bookclerk_config::RelayedLevel::Info => {
            tracing::info!(target: "bookclerk::spawn", guest_ref = plugin, sibling = tag, "{text}");
        }
        bookclerk_config::RelayedLevel::Warn => {
            tracing::warn!(target: "bookclerk::spawn", guest_ref = plugin, sibling = tag, "{text}");
        }
    }
    if spawn_diag_stderr_enabled() {
        eprintln!("bookclerk-spawn: [{tag}] {line}");
        let _ = std::io::Write::flush(&mut std::io::stderr());
    }
}

fn push_stderr_tail(tail: &Mutex<VecDeque<String>>, line: &str) {
    let Ok(mut buf) = tail.lock() else {
        return;
    };
    push_capped_line(
        &mut buf,
        line,
        STDERR_TAIL_LINE_BYTES,
        STDERR_TAIL_TOTAL_BYTES,
        STDERR_TAIL_LINES,
    );
}

/// Chunked line reader with a hard cap and a discard-until-newline drain.
struct GuestLineReader<R> {
    inner: R,
    pending: VecDeque<u8>,
}

impl<R> GuestLineReader<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            pending: VecDeque::new(),
        }
    }
}

impl<R> GuestLineReader<R>
where
    R: AsyncRead + Unpin,
{
    async fn next_line(&mut self) -> std::io::Result<Option<String>> {
        let mut kept = Vec::new();
        let mut truncated = false;
        let mut saw = false;
        loop {
            if self.pending.is_empty() {
                let mut buf = [0_u8; 4096];
                let n = self.inner.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                self.pending.extend(buf[..n].iter().copied());
            }
            while let Some(byte) = self.pending.pop_front() {
                if byte == b'\n' {
                    return Ok(Some(bounded_guest_line(&kept, truncated)));
                }
                saw = true;
                if byte == b'\r' {
                    continue;
                }
                if kept.len() < STDERR_TAIL_LINE_BYTES {
                    kept.push(byte);
                } else {
                    truncated = true;
                }
            }
        }
        if !saw {
            return Ok(None);
        }
        Ok(Some(bounded_guest_line(&kept, truncated)))
    }
}

fn bounded_guest_line(bytes: &[u8], truncated: bool) -> String {
    let valid = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(err) => {
            let up = err.valid_up_to();
            std::str::from_utf8(&bytes[..up]).unwrap_or("")
        }
    };
    if !truncated {
        return valid.to_string();
    }
    let room = STDERR_TAIL_LINE_BYTES.saturating_sub(STDERR_TRUNCATED.len());
    let mut out = truncate_utf8(valid, room).to_string();
    out.push_str(STDERR_TRUNCATED);
    out
}

/// Guest process status plus captured stderr, for describe/spawn failures.
pub(crate) fn spawn_failure_detail(
    child: &mut Child,
    guest: Option<&mut Child>,
    stderr_tail: &Arc<Mutex<VecDeque<String>>>,
) -> String {
    let mut parts = vec![child_status("gateway", child)];
    if let Some(guest) = guest {
        parts.push(child_status("guest", guest));
    }
    let status = parts.join("; ");
    let stderr = stderr_tail_text(stderr_tail);
    if stderr.is_empty() {
        status
    } else {
        format!("{status}\n--- guest stderr ---\n{stderr}")
    }
}

fn child_status(tag: &str, child: &mut Child) -> String {
    // Do not reap here. A later group kill still needs the leader's start time.
    #[cfg(unix)]
    {
        match child.id() {
            Some(pid) if exited_without_reaping(pid) => format!("{tag} exited"),
            Some(_) => format!("{tag} still running"),
            None => format!("{tag} already reaped"),
        }
    }
    #[cfg(not(unix))]
    {
        match child.try_wait() {
            Ok(Some(st)) => format!("{tag} exited: {st}"),
            Ok(None) => format!("{tag} still running"),
            Err(e) => format!("{tag} wait error: {e}"),
        }
    }
}

/// Attaches [`spawn_failure_detail`] without losing the ABI error class.
pub(crate) fn with_spawn_detail(err: PluginError, extra: String) -> PluginError {
    match err {
        PluginError::Unavailable { message, details } => PluginError::Unavailable {
            message: format!("{message}; {extra}"),
            details,
        },
        PluginError::RateLimited {
            message,
            retry_after,
            details,
        } => PluginError::RateLimited {
            message: format!("{message}; {extra}"),
            retry_after,
            details,
        },
        PluginError::Message(message) => PluginError::message(format!("{message}; {extra}")),
        PluginError::Abi {
            code,
            message,
            details,
        } => PluginError::Abi {
            code,
            message: format!("{message}; {extra}"),
            details,
        },
        other => PluginError::message(format!("{other}; {extra}")),
    }
}

/// Applies host-implied network overlays to a persisted spawn grant.
pub(crate) fn effective_spawn_grant(
    persisted: &PluginGrant,
    plugin: &DiscoveredPlugin,
    config: &Config,
) -> PluginGrant {
    let mut grant = persisted.clone();
    crate::consent::overlay_host_implied_network(
        &mut grant,
        plugin,
        config,
        &overlay_discovered_plugins(config, plugin),
    );
    grant
}

/// Occupancy list used to uniquify host overlays, always including `plugin`.
///
/// Must **not** call [`crate::discover_plugins`]: that re-hashes every staged
/// payload (debug guest binaries are hundreds of MiB) on each spawn.
pub(crate) fn overlay_discovered_plugins(
    config: &Config,
    plugin: &DiscoveredPlugin,
) -> Vec<DiscoveredPlugin> {
    match crate::discover::discover_occupancy_plugins(config) {
        Ok(mut list) => {
            list.retain(|found| found.root != plugin.root);
            list.push(plugin.clone());
            list
        }
        Err(err) => {
            tracing::warn!(
                error = %err,
                "overlay occupancy scan failed; skipping host-implied network overlay"
            );
            Vec::new()
        }
    }
}

fn stderr_tail_text(tail: &Arc<Mutex<VecDeque<String>>>) -> String {
    tail.lock()
        .map(|buf| join_capped_lines(&buf, STDERR_TAIL_TOTAL_BYTES))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spawn_log_lines_carry_the_step_without_the_process_wide_number() {
        assert_eq!(
            step_of("bookclerk-spawn: stage 29: spawn begin plugin=x"),
            "spawn begin plugin=x"
        );
        assert_eq!(step_of("no prefix here"), "no prefix here");
        assert_eq!(
            step_of("bookclerk-spawn: stage 3"),
            "bookclerk-spawn: stage 3"
        );
    }

    #[test]
    fn injected_endpoint_specs_reject_the_other_platform_and_collisions() {
        assert!(parse_injected_unix_fd("").unwrap().is_none());
        assert!(parse_injected_unix_fd("   ").unwrap().is_none());
        assert_eq!(parse_injected_unix_fd("fd:15").unwrap(), Some(15));
        assert_eq!(parse_injected_unix_fd("fd:4").unwrap(), Some(4));
        assert_eq!(parse_injected_unix_fd("fd:3").unwrap(), Some(3));
        assert!(parse_injected_unix_fd("fd:2").is_err());
        assert!(parse_injected_unix_fd("fd:0").is_err());
        assert!(parse_injected_unix_fd("handle:10,handle:12").is_err());
        assert!(parse_injected_unix_fd("fd:nope").is_err());

        assert!(parse_injected_handle_pair("").unwrap().is_none());
        assert_eq!(
            parse_injected_handle_pair("handle:10,handle:12").unwrap(),
            Some((10, 12))
        );
        assert_eq!(
            parse_injected_handle_pair("  handle:10 , handle:12 ").unwrap(),
            Some((10, 12))
        );
        assert!(parse_injected_handle_pair("handle:10,handle:10").is_err());
        assert!(parse_injected_handle_pair("fd:4").is_err());
        assert!(parse_injected_handle_pair("handle:10").is_err());
        assert!(parse_injected_handle_pair("handle:10,fd:4").is_err());
    }

    /// A parent descriptor numbered like the guest proxy slot must still be the
    /// extra socket after the proxy is installed on that number.
    #[cfg(unix)]
    #[test]
    fn extra_socket_kept_when_its_number_is_the_proxy_slot() {
        use std::io::{Read, Write};
        use std::os::fd::{FromRawFd, IntoRawFd, RawFd};
        use std::os::unix::net::UnixStream;

        fn stream_pair() -> (UnixStream, RawFd) {
            let (host, guest) = UnixStream::pair().expect("socketpair");
            host.set_nonblocking(true).expect("host nonblocking");
            (host, guest.into_raw_fd())
        }

        let proxy_slot = std::fs::File::open("/dev/null")
            .expect("reserve proxy slot")
            .into_raw_fd();
        let extra_slot = std::fs::File::open("/dev/null")
            .expect("reserve extra slot")
            .into_raw_fd();
        let (mut proxy_host, mut proxy_guest) = stream_pair();
        let (mut extra_host, extra_guest) = stream_pair();
        let extra_src = if extra_guest == proxy_slot {
            extra_guest
        } else {
            let rc = unsafe { libc::dup2(extra_guest, proxy_slot) };
            assert!(
                rc >= 0,
                "dup2 extra onto proxy slot: {}",
                std::io::Error::last_os_error()
            );
            unsafe { libc::close(extra_guest) };
            proxy_slot
        };
        if proxy_guest == proxy_slot || proxy_guest == extra_slot {
            let away = dup_cloexec_at_least(proxy_guest, proxy_slot.max(extra_slot) + 1)
                .expect("move proxy off a slot");
            unsafe { libc::close(proxy_guest) };
            proxy_guest = away;
        }

        inherit_mapped_fds(proxy_guest, proxy_slot, Some(extra_src), extra_slot)
            .expect("install proxy and extra");

        proxy_host.write_all(b"P").expect("write proxy");
        extra_host.write_all(b"E").expect("write extra");
        let mut proxy_end = unsafe { UnixStream::from_raw_fd(proxy_slot) };
        let mut extra_end = unsafe { UnixStream::from_raw_fd(extra_slot) };
        proxy_end
            .set_nonblocking(true)
            .expect("proxy slot nonblocking");
        extra_end
            .set_nonblocking(true)
            .expect("extra slot nonblocking");
        let mut buf = [0u8; 1];
        proxy_end.read_exact(&mut buf).expect("read proxy slot");
        assert_eq!(buf, [b'P']);
        extra_end.read_exact(&mut buf).expect("read extra slot");
        assert_eq!(buf, [b'E']);
    }

    #[test]
    fn observe_metadata_is_not_transfer_permission() {
        assert_eq!(parse_observe_request(None).unwrap(), ObserveKind::Off);
        assert_eq!(parse_observe_request(Some("")).unwrap(), ObserveKind::Off);
        assert_eq!(parse_observe_request(Some("1")).unwrap(), ObserveKind::Slot);
        assert_eq!(
            parse_observe_request(Some(" true ")).unwrap(),
            ObserveKind::Slot
        );
        assert!(parse_observe_request(Some("fd:4")).is_err());
        #[cfg(not(windows))]
        assert!(parse_observe_request(Some("handle:10,handle:12")).is_err());
        #[cfg(windows)]
        assert_eq!(
            parse_observe_request(Some("handle:10,handle:12")).unwrap(),
            ObserveKind::Handles(10, 12)
        );
    }

    #[test]
    fn channel_tag_file_is_written_only_when_requested() {
        assert!(!channel_ident_requested(None));
        assert!(!channel_ident_requested(Some("")));
        assert!(!channel_ident_requested(Some("0")));
        assert!(channel_ident_requested(Some("1")));
        assert!(channel_ident_requested(Some("true")));
        let dir = tempfile::tempdir().expect("tempdir");
        assert!(write_channel_tag(dir.path(), false).unwrap().is_none());
        assert!(!dir.path().join(TEST_CHANNEL_TAG_FILE).exists());
        let tag = write_channel_tag(dir.path(), true).unwrap().expect("tag");
        assert!(tag.starts_with("ch-"));
        assert_eq!(
            std::fs::read_to_string(dir.path().join(TEST_CHANNEL_TAG_FILE)).unwrap(),
            tag
        );
    }

    #[test]
    fn spawn_diagnostics_redact_session_challenges() {
        let challenge = "ab".repeat(32);
        assert_eq!(challenge.len(), 64);
        let line = bookclerk_sandbox::redact_diagnostic_text(&format!(
            "café plugin=probe BOOKCLERK_SESSION_CHALLENGE={challenge} tail"
        ));
        assert!(!line.contains(&challenge));
        assert!(line.contains("[redacted]"));
        assert!(line.contains("[redacted-env]"));
        assert!(line.contains("tail"));
        assert!(line.contains("café"));
        assert!(!line.contains('Ã'));
        assert!(!line.contains('©'));
    }

    #[test]
    fn spawn_diagnostics_redact_tokens_that_cross_the_cap() {
        let secret = "ab".repeat(32);
        let across = format!("{}{secret}", "x".repeat(449));
        assert_eq!(across.len(), 513);
        assert_stage_redaction(&across, &secret, true);

        let before = format!("before {secret} after");
        assert_stage_redaction(&before, &secret, true);

        let after_secret = "ef".repeat(32);
        let after = format!("{}{after_secret}", "x".repeat(SPAWN_DIAG_RECORD_BYTES));
        assert_stage_redaction(&after, &after_secret, false);

        let env = format!("{}BOOKCLERK_SESSION_CHALLENGE", "n".repeat(500));
        assert_stage_redaction(&env, "BOOKCLERK_SESSION_CHALLENGE", true);

        let multi_secret = "12".repeat(32);
        let multibyte = format!("{}{multi_secret}", "café".repeat(100));
        assert_stage_redaction(&multibyte, &multi_secret, true);

        let body63 = format!("{}c", "ab".repeat(31));
        let hex63 = format!("{}{body63}", "q".repeat(449));
        let event = capture_stage_event(&hex63);
        assert!(event.contains(&body63), "{event}");
        assert!(!event.contains("[redacted]"), "{event}");
    }

    fn assert_stage_redaction(message: &str, secret: &str, expect_marker: bool) {
        let direct = redact_capped(message, SPAWN_DIAG_RECORD_BYTES);
        assert!(direct.len() <= SPAWN_DIAG_RECORD_BYTES);
        assert!(!direct.contains(&secret[..secret.len().min(16)]));
        let event = capture_stage_event(message);
        assert!(
            event.contains(&direct),
            "stage event dropped the capped redaction\nevent: {event}\ndirect: {direct}"
        );
        let prefix = &secret[..secret.len().min(16)];
        assert!(
            !event.contains(prefix),
            "stage event kept a challenge prefix ({} bytes)",
            event.len()
        );
        let snap = recent_spawn_diagnostics();
        assert!(snap.len() <= SPAWN_DIAG_TOTAL_BYTES);
        assert!(
            !snap.contains(prefix),
            "stage snapshot kept a challenge prefix ({} bytes)",
            snap.len()
        );
        assert!(!event.contains('Ã'), "{event}");
        assert!(!snap.contains('Ã'));
        if expect_marker {
            assert!(
                event.contains("[redacted"),
                "stage event dropped the marker: {event}"
            );
        } else {
            assert!(!event.contains("[redacted"), "{event}");
        }
    }

    fn capture_stage_event(message: &str) -> String {
        for _ in 0..40 {
            let text = capture_stage_event_once(message);
            if !text.is_empty() {
                return text;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        String::new()
    }

    fn capture_stage_event_once(message: &str) -> String {
        use std::io::Write;
        use std::sync::{Arc, Mutex};

        struct Buf(Arc<Mutex<Vec<u8>>>);
        impl Write for Buf {
            fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
                self.0.lock().expect("log buf").extend_from_slice(data);
                Ok(data.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let bytes = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&bytes);
        let subscriber = tracing_subscriber::fmt()
            .json()
            .with_ansi(false)
            .with_env_filter(tracing_subscriber::EnvFilter::new("bookclerk=info"))
            .with_writer(move || Buf(Arc::clone(&sink)))
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            // Other tests emit this callsite with no subscriber, which caches
            // the event as disabled for the process. Rebuild while this
            // subscriber is installed so the line is actually recorded.
            tracing::callsite::rebuild_interest_cache();
            note_spawn_stage(message);
        });
        let text = String::from_utf8(bytes.lock().expect("log buf").clone()).expect("utf-8 log");
        text
    }

    #[test]
    fn spawn_diagnostics_snapshot_is_byte_bounded() {
        for _ in 0..200 {
            note_spawn_stage(&format!("café-{}", "x".repeat(4_000)));
        }
        let snap = recent_spawn_diagnostics();
        assert!(snap.len() <= SPAWN_DIAG_TOTAL_BYTES);
        assert!(snap.contains("café"));
        assert!(!snap.contains(&"x".repeat(1_000)));
        assert!(!snap.contains('Ã'));
    }

    #[test]
    fn json_logging_is_structured_and_filtered() {
        let info = capture_spawn_logs("bookclerk=info", "json-café-info");
        let warn = capture_spawn_logs("bookclerk=warn", "json-café-warn");
        assert!(
            info.lines()
                .all(|line| serde_json::from_str::<serde_json::Value>(line).is_ok()),
            "stderr sink was not JSON: {info}"
        );
        assert!(info.contains("json-café-info"), "{info}");
        assert!(info.contains("café"));
        assert!(!info.contains('Ã'));
        assert!(
            !warn.contains("json-café-warn"),
            "warn filter kept an info spawn line: {warn}"
        );
    }

    #[test]
    fn guest_stderr_keeps_its_own_level_up_to_warn() {
        use std::io::Write;
        use std::sync::{Arc, Mutex};

        struct Buf(Arc<Mutex<Vec<u8>>>);
        impl Write for Buf {
            fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
                self.0.lock().expect("log buf").extend_from_slice(data);
                Ok(data.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let bytes = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&bytes);
        let subscriber = tracing_subscriber::fmt()
            .json()
            .with_ansi(false)
            .with_env_filter(tracing_subscriber::EnvFilter::new("bookclerk=trace"))
            .with_writer(move || Buf(Arc::clone(&sink)))
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            tracing::callsite::rebuild_interest_cache();
            emit_guest_stderr_record("probe", "guest", "TRACE relay-trace");
            emit_guest_stderr_record("probe", "guest", "2026-11-20T10:00:00Z DEBUG relay-debug");
            emit_guest_stderr_record("probe", "guest", "ERROR relay-error");
        });
        let text = String::from_utf8(bytes.lock().expect("log buf").clone()).expect("utf-8 log");
        let level_of = |token: &str| {
            text.lines()
                .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
                .find(|v| v["fields"]["message"].as_str() == Some(token))
                .and_then(|v| v["level"].as_str().map(str::to_owned))
        };
        assert_eq!(level_of("relay-trace").as_deref(), Some("TRACE"), "{text}");
        assert_eq!(level_of("relay-debug").as_deref(), Some("DEBUG"), "{text}");
        assert_eq!(level_of("relay-error").as_deref(), Some("WARN"), "{text}");
        assert!(text.contains("\"guest_ref\":\"probe\""), "{text}");
    }

    /// A guest line read while one call is in flight is logged inside that
    /// call's span (so in its caller's trace); one read with no call in
    /// flight is not.
    #[tokio::test]
    async fn a_guest_line_goes_under_the_call_in_flight() {
        use std::io::Write;
        use std::sync::{Arc, Mutex};
        use tokio::io::AsyncWriteExt as _;

        struct Buf(Arc<Mutex<Vec<u8>>>);
        impl Write for Buf {
            fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
                self.0.lock().expect("log buf").extend_from_slice(data);
                Ok(data.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let bytes = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&bytes);
        let subscriber = tracing_subscriber::fmt()
            .json()
            .with_span_list(true)
            .with_ansi(false)
            .with_env_filter(tracing_subscriber::EnvFilter::new("trace"))
            .with_writer(move || Buf(Arc::clone(&sink)))
            .finish();
        let _default = tracing::subscriber::set_default(subscriber);
        tracing::callsite::rebuild_interest_cache();
        let tail = Mutex::new(VecDeque::new());
        let drain = |line: &'static [u8], calls: crate::call_scope::CallScope| {
            let tail = &tail;
            async move {
                let (client, mut server) = tokio::io::duplex(1024);
                server.write_all(line).await.expect("write");
                drop(server);
                drain_guest_stderr("probe", "guest", client, tail, &calls).await;
            }
        };
        let calls = crate::call_scope::CallScope::default();
        let in_flight = calls.begin(tracing::info_span!("plugin.call", method = "storefront"));
        drain(b"INFO line-in-call\n", calls.clone()).await;
        drop(in_flight);
        drain(
            b"INFO line-outside\n",
            crate::call_scope::CallScope::default(),
        )
        .await;
        let text = String::from_utf8(bytes.lock().expect("log buf").clone()).expect("utf-8 log");
        let spans_of = |token: &str| {
            text.lines()
                .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
                .find(|v| v["fields"]["message"].as_str() == Some(token))
                .map(|v| v["spans"].to_string())
        };
        let in_call = spans_of("line-in-call").expect("logged");
        assert!(in_call.contains("plugin.call"), "{text}");
        let outside = spans_of("line-outside").expect("logged");
        assert!(!outside.contains("plugin.call"), "{text}");
    }

    fn capture_spawn_logs(filter: &str, token: &str) -> String {
        use std::io::Write;
        use std::sync::{Arc, Mutex};

        struct Buf(Arc<Mutex<Vec<u8>>>);
        impl Write for Buf {
            fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
                self.0.lock().expect("log buf").extend_from_slice(data);
                Ok(data.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let bytes = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&bytes);
        let subscriber = tracing_subscriber::fmt()
            .json()
            .with_ansi(false)
            .with_env_filter(tracing_subscriber::EnvFilter::new(filter))
            .with_writer(move || Buf(Arc::clone(&sink)))
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            note_spawn_stage(token);
            emit_guest_stderr_record("probe", "guest", token);
        });
        let text = String::from_utf8(bytes.lock().expect("log buf").clone()).expect("utf-8 log");
        text
    }

    #[tokio::test]
    async fn guest_stderr_is_byte_capped_and_leaves_the_stage_ring() {
        use tokio::io::AsyncWriteExt;

        let (client, mut server) = tokio::io::duplex(64 * 1024);
        let token = "guest-café-token";
        let tail = Arc::new(Mutex::new(VecDeque::new()));
        let tail_task = Arc::clone(&tail);
        let drained = bookclerk_config::task::spawn(async move {
            drain_guest_stderr(
                "probe",
                "guest",
                client,
                tail_task.as_ref(),
                &crate::call_scope::CallScope::default(),
            )
            .await;
        });
        let chunk = vec![b'B'; 8192];
        server.write_all(token.as_bytes()).await.expect("token");
        let mut written = 0usize;
        while written < 2_000_000 {
            server.write_all(&chunk).await.expect("pad");
            written += chunk.len();
        }
        server
            .write_all(b"\nafter-newline\n")
            .await
            .expect("tail line");
        drop(server);
        drained.await.expect("drain");
        let text = stderr_tail_text(&tail);
        assert!(text.len() <= STDERR_TAIL_TOTAL_BYTES, "{}", text.len());
        assert!(text.contains(token), "{text}");
        assert!(text.contains("café"));
        assert!(text.contains("after-newline"), "{text}");
        assert!(!text.contains(&"B".repeat(1_000)));
        assert!(!text.contains('Ã'));
        for line in text.lines() {
            assert!(line.len() <= STDERR_TAIL_LINE_BYTES, "{}", line.len());
        }
        drop(tail);
        let stages = recent_spawn_diagnostics();
        assert!(!stages.contains(token));
        assert!(!stages.contains("after-newline"));
    }

    #[test]
    fn only_a_guest_whose_jail_holds_a_card_gets_the_card_settings() {
        let keys = |start: &Start| {
            let mut cmd = Command::new("guest");
            apply_gpu_env(&mut cmd, start, std::path::Path::new("/state/data"));
            cmd.as_std()
                .get_envs()
                .map(|(key, _)| key.to_string_lossy().into_owned())
                .collect::<BTreeSet<String>>()
        };
        let confined = |gpu| Start::Confined {
            launcher: PathBuf::from("bookclerk-jail"),
            spec: Box::new(bookclerk_sandbox::Spec {
                gpu,
                ..bookclerk_sandbox::Spec::new("plugin:listener:guest")
            }),
        };
        assert!(keys(&confined(None)).is_empty());
        assert!(keys(&Start::Unconfined {
            reason: "isolation off".into()
        })
        .is_empty());
        let with_card = keys(&confined(Some(bookclerk_sandbox::GpuAccess {
            devices: vec![PathBuf::from("/dev/nvidiactl")],
            listen_socket: false,
        })));
        for key in [
            "XDG_CACHE_HOME",
            "CUDA_CACHE_PATH",
            "VK_LOADER_LAYERS_DISABLE",
        ] {
            assert!(with_card.contains(key), "{key} in {with_card:?}");
        }
        for key in &with_card {
            assert!(!guest_env_forbidden_key(key), "{key}");
        }
    }

    #[test]
    fn guest_env_contract_excludes_gateway_secrets() {
        let extra = [("BOOKCLERK_SQLITE_PATH", OsString::from("/tmp/library.db"))];
        let keys = curated_guest_env_keys(&extra);
        assert!(keys.contains("BOOKCLERK_PLUGIN_ID"));
        assert!(keys.contains("BOOKCLERK_PLUGIN_ROOT"));
        assert!(keys.contains("BOOKCLERK_SOCKET_PROXY"));
        assert!(keys.contains("BOOKCLERK_SQLITE_PATH"));
        assert!(keys.contains("HOME"));
        assert!(keys.contains("TMPDIR"));
        for key in &keys {
            assert!(
                !guest_env_forbidden_key(key),
                "guest env must not contain {key}"
            );
        }
        assert!(!keys.contains(GATEWAY_GUEST_RPC_ENV));
        assert!(!keys.contains(GATEWAY_GUEST_RPC_WRITE_ENV));
        assert!(!keys.contains(GATEWAY_PROXY_ENV));
        assert!(!keys.contains(WORKERD_STATE_DIR_ENV));
        assert!(!keys.contains(bookclerk_sandbox::SPEC_ENV));
        assert!(!keys
            .iter()
            .any(|k| k.starts_with("BOOKCLERK_WORKERD_GRANT_")));
        assert!(!keys.iter().any(|k| k.starts_with("BOOKCLERK_JAIL_")));
    }

    #[test]
    fn outer_job_fails_closed_unless_the_gap_is_explicitly_unsupported() {
        use bookclerk_config::Isolation;
        assert_eq!(
            decide_outer_job(Isolation::Required, None),
            OuterJobDecision::Present
        );
        assert_eq!(
            decide_outer_job(Isolation::Required, Some(OuterJobFailure::Unsupported)),
            OuterJobDecision::FailClosed
        );
        assert_eq!(
            decide_outer_job(Isolation::Required, Some(OuterJobFailure::Failed)),
            OuterJobDecision::FailClosed
        );
        assert_eq!(
            decide_outer_job(Isolation::BestEffort, Some(OuterJobFailure::Failed)),
            OuterJobDecision::FailClosed
        );
        assert_eq!(
            decide_outer_job(Isolation::BestEffort, Some(OuterJobFailure::Unsupported)),
            OuterJobDecision::AbsentUnsupported
        );
        assert_eq!(
            decide_outer_job(Isolation::Off, Some(OuterJobFailure::Unsupported)),
            OuterJobDecision::AbsentUnsupported
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn stat_starttime_is_the_token_after_the_comm_field() {
        // Field 22 is the 20th whitespace token after the last ')'.
        let stat = "9 (comm with) parens) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 4242 99";
        assert_eq!(linux_start_ticks(stat), Some(4242));
    }

    #[cfg(unix)]
    fn process_alive(pid: u32) -> bool {
        let rc = unsafe { libc::kill(pid as i32, 0) };
        if rc == 0 {
            true
        } else {
            std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
        }
    }

    /// A `kinfo_proc` record with `pid` and start time `sec`.`usec` at the
    /// offsets the kernel writes them.
    #[cfg(target_os = "macos")]
    fn kinfo_record(pid: i32, sec: i64, usec: i32) -> Vec<u8> {
        let mut buf = vec![0u8; KINFO_PROC_SIZE];
        buf[KINFO_START_SEC_OFFSET..KINFO_START_SEC_OFFSET + 8].copy_from_slice(&sec.to_ne_bytes());
        buf[KINFO_START_USEC_OFFSET..KINFO_START_USEC_OFFSET + 4]
            .copy_from_slice(&usec.to_ne_bytes());
        buf[KINFO_PID_OFFSET..KINFO_PID_OFFSET + 4].copy_from_slice(&pid.to_ne_bytes());
        buf
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn kinfo_proc_parse_reads_pid_and_start_and_rejects_bad_records() {
        assert_eq!(
            parse_kinfo_proc(&kinfo_record(4321, 1_700_000_000, 123_456)),
            Some((
                4321,
                ProcessStart::MacMicros {
                    sec: 1_700_000_000,
                    usec: 123_456
                }
            ))
        );
        // No such process: sysctl writes nothing.
        assert_eq!(parse_kinfo_proc(&[]), None);
        let record = kinfo_record(1, 1, 1);
        assert_eq!(parse_kinfo_proc(&record[..KINFO_PROC_SIZE - 1]), None);
        assert_eq!(parse_kinfo_proc(&kinfo_record(1, -1, 0)), None);
        assert_eq!(parse_kinfo_proc(&kinfo_record(1, 0, -1)), None);
    }

    /// The live record for this test process carries its own pid and a start
    /// time in the past.
    #[cfg(target_os = "macos")]
    #[test]
    fn kinfo_proc_reads_this_process() {
        let ProcessStart::MacMicros { sec, usec } =
            read_process_start(std::process::id()).expect("own start time");
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_secs();
        assert!(sec > 0 && sec <= now, "start {sec} not before now {now}");
        assert!(usec < 1_000_000);
    }

    #[cfg(unix)]
    #[test]
    fn mismatched_start_time_does_not_signal_the_group() {
        use std::os::unix::process::CommandExt;
        let mut cmd = std::process::Command::new("sleep");
        cmd.arg("30");
        cmd.process_group(0);
        let mut child = with_fd_spawn_lock(|| cmd.spawn()).expect("sleep");
        let pid = child.id();
        let identity = ProcessIdentity::capture(Some(pid)).expect("start time");
        assert!(identity.still_same());
        identity.clone().with_bogus_start().kill_if_same();
        assert!(
            process_alive(pid),
            "a mismatched start time must not signal the live pid"
        );
        identity.kill_if_same();
        let _ = child.wait();
        assert!(
            !process_alive(pid),
            "matching identity must reap the leader"
        );
    }

    /// Both start modes keep the guest off the terminal the host runs on, and
    /// lead the process group that teardown signals.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_guest_starts_in_a_session_of_its_own() {
        // Stands in for the launcher and ignores the arguments it gets.
        let launcher = tempfile::tempdir().expect("tempdir");
        let script = launcher.path().join("launcher.sh");
        std::fs::write(&script, "#!/bin/sh\nexec sleep 30\n").expect("write launcher");
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .expect("chmod");
        let starts = [
            Start::Confined {
                launcher: script.clone(),
                spec: Box::new(bookclerk_sandbox::Spec::new("test")),
            },
            Start::Unconfined {
                reason: "test".into(),
            },
        ];
        for start in starts {
            let mut cmd = command_for_start(&start, &script, &[]);
            cmd.kill_on_drop(true);
            let mut child = with_fd_spawn_lock(|| cmd.spawn()).expect("spawn");
            let pid = child.id().expect("pid") as libc::pid_t;
            let (session, group) = unsafe { (libc::getsid(pid), libc::getpgid(pid)) };
            child.kill().await.expect("kill");
            assert_eq!(session, pid, "leads its session");
            assert_eq!(group, pid, "leads its process group");
        }
    }

    #[cfg(unix)]
    #[test]
    fn process_group_kill_reaps_a_descendant_of_the_leader() {
        use std::os::unix::process::CommandExt;
        let mut cmd = std::process::Command::new("sh");
        cmd.arg("-c").arg("sleep 30 & echo $!; wait");
        cmd.process_group(0);
        cmd.stdout(std::process::Stdio::piped());
        let mut child = with_fd_spawn_lock(|| cmd.spawn()).expect("sh");
        let leader = ProcessIdentity::capture(Some(child.id())).expect("leader");
        let stdout = child.stdout.take().expect("stdout");
        let mut line = String::new();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(stdout), &mut line)
            .expect("descendant pid");
        let descendant: u32 = line.trim().parse().expect("pid");
        assert!(process_alive(descendant));
        leader.kill_if_same();
        let _ = child.wait();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < deadline && process_alive(descendant) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(
            !process_alive(descendant),
            "a descendant that stays in the leader's process group must exit"
        );
        assert!(!process_alive(leader.pid));
    }

    /// Leader exit must be visible without a reap, so a later group kill still
    /// sees the start time and the same-group descendant dies.
    #[cfg(unix)]
    #[test]
    fn observing_leader_exit_still_kills_the_same_group_descendant() {
        use std::os::unix::process::CommandExt;
        let mut cmd = std::process::Command::new("sh");
        cmd.arg("-c").arg("trap '' HUP; sleep 60 & echo $!; exit");
        cmd.process_group(0);
        cmd.stdout(std::process::Stdio::piped());
        let mut child = with_fd_spawn_lock(|| cmd.spawn()).expect("sh");
        let leader = ProcessIdentity::capture(Some(child.id())).expect("leader");
        let stdout = child.stdout.take().expect("stdout");
        let mut line = String::new();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(stdout), &mut line)
            .expect("descendant pid");
        let descendant: u32 = line.trim().parse().expect("pid");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !exited_without_reaping(leader.pid) {
            assert!(
                std::time::Instant::now() < deadline,
                "leader did not exit while its descendant stayed up"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            exited_without_reaping(leader.pid),
            "a second observation must not reap the leader"
        );
        assert!(
            leader.still_same(),
            "the zombie leader must keep the start time captured at spawn"
        );
        assert!(
            process_alive(descendant),
            "descendant must still be alive when the leader is only observed"
        );
        leader.kill_if_same();
        let _ = child.wait();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < deadline && process_alive(descendant) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(
            !process_alive(descendant),
            "observing leader exit must still let the group kill reach the descendant"
        );
        assert!(!process_alive(leader.pid));
    }

    /// `setsid` leaves the leader's process group. A delegated cgroup still
    /// contains that descendant; without one, group kill does not.
    #[cfg(target_os = "linux")]
    #[test]
    fn setsid_descendant_is_contained_only_by_a_delegated_cgroup() {
        use std::os::unix::process::CommandExt;
        let mut cmd = std::process::Command::new("sh");
        cmd.arg("-c").arg("setsid sleep 30 & echo $!; wait");
        cmd.process_group(0);
        cmd.stdout(std::process::Stdio::piped());
        let mut child = with_fd_spawn_lock(|| cmd.spawn()).expect("sh");
        let leader = ProcessIdentity::capture(Some(child.id())).expect("leader");
        let stdout = child.stdout.take().expect("stdout");
        let mut line = String::new();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(stdout), &mut line)
            .expect("setsid pid");
        let escaped: u32 = line.trim().parse().expect("pid");
        assert!(process_alive(escaped));
        let detached = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            let stat = std::fs::read_to_string(format!("/proc/{escaped}/stat")).unwrap_or_default();
            let pgrp = stat
                .rsplit_once(')')
                .and_then(|(_, rest)| rest.split_whitespace().nth(2))
                .and_then(|token| token.parse::<u32>().ok());
            if pgrp == Some(escaped) {
                break;
            }
            assert!(
                std::time::Instant::now() < detached,
                "setsid descendant did not leave the leader's process group"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        leader.kill_if_same();
        let _ = child.wait();
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(
            process_alive(escaped),
            "process-group kill must not be treated as covering setsid"
        );

        let limits = bookclerk_sandbox::ResourceLimits {
            memory_bytes: None,
            cpu_rate_percent: None,
            active_processes: Some(32),
        };
        let suffix = format!(
            "setsid-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or(0)
        );
        match bookclerk_sandbox::create_session_cgroup(&limits, &suffix) {
            Ok(dir) => {
                if let Err(err) = std::fs::write(dir.join("cgroup.procs"), format!("{escaped}")) {
                    eprintln!(
                        "could not move the setsid descendant into {}: {err}. \
                         process-group kill is the fallback and does not cover setsid",
                        dir.display()
                    );
                    unsafe {
                        libc::kill(escaped as i32, libc::SIGKILL);
                    }
                    let _ = bookclerk_sandbox::destroy_session_cgroup(&dir);
                    return;
                }
                bookclerk_sandbox::destroy_session_cgroup(&dir)
                    .expect("cgroup destroy reaps members and removes the leaf");
                assert!(
                    !process_alive(escaped),
                    "a delegated cgroup must reap the setsid descendant"
                );
                assert!(!dir.exists(), "the leaf must be removed");
            }
            Err(err) => {
                eprintln!(
                    "delegated cgroup unavailable ({err}); process-group kill is the fallback \
                     and does not cover a descendant that calls setsid"
                );
                unsafe {
                    libc::kill(escaped as i32, libc::SIGKILL);
                }
            }
        }
    }

    /// The guest's stdin and stdout are its RPC end. Fd 3 is its proxy end.
    /// The gateway RPC end and the host proxy end stay in the parent.
    /// Socketpair ends have distinct inodes, so the parent reads `/proc/<pid>/fd`
    /// while the child is still alive.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn guest_stdio_does_not_include_the_gateway_rpc_end() {
        fn socket_id(link: &DuplexLink) -> String {
            std::fs::read_link(format!("/proc/self/fd/{}", link.as_raw_fd()))
                .expect("socket link")
                .to_string_lossy()
                .into_owned()
        }
        fn child_sockets(pid: u32) -> String {
            let dir = std::fs::read_dir(format!("/proc/{pid}/fd")).expect("child fds");
            let mut names = Vec::new();
            for entry in dir.flatten() {
                if let Ok(target) = std::fs::read_link(entry.path()) {
                    names.push(target.to_string_lossy().into_owned());
                }
            }
            names.join("\n")
        }
        /// `CLOEXEC` closes descriptors at `exec`, not at `fork`. `/proc/<pid>/fd`
        /// before `exec` still lists the parent's sockets.
        async fn wait_until_exec_sleep(pid: u32) {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
                if comm.trim() == "sleep" {
                    return;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "child {pid} did not exec sleep (comm {comm:?})"
                );
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        }
        fn count_fd(text: &str, id: &str) -> usize {
            text.lines().filter(|line| *line == id).count()
        }

        let (rpc_gateway, rpc_guest) = DuplexLink::pair().expect("rpc pair");
        let (proxy_host, proxy_guest) = DuplexLink::pair().expect("proxy pair");
        let rpc_guest_id = socket_id(&rpc_guest);
        let rpc_gateway_id = socket_id(&rpc_gateway);
        let proxy_guest_id = socket_id(&proxy_guest);
        let proxy_host_id = socket_id(&proxy_host);

        let mut cmd = Command::new("sleep");
        cmd.arg("30").stderr(Stdio::null());
        inherit_unix_guest(&mut cmd, rpc_guest, &proxy_guest).expect("inherit guest");
        let mut child = with_fd_spawn_lock(|| cmd.spawn()).expect("spawn guest shape");
        let pid = child.id().expect("guest pid");
        wait_until_exec_sleep(pid).await;
        let text = child_sockets(pid);
        let _ = child.start_kill();
        let _ = child.wait().await;
        assert_eq!(
            count_fd(&text, &proxy_guest_id),
            1,
            "proxy fd should be the dup2 destination only\n{text}"
        );
        assert_eq!(
            count_fd(&text, &rpc_guest_id),
            2,
            "guest RPC end belongs on stdin and stdout\n{text}"
        );
        assert!(
            count_fd(&text, &rpc_gateway_id) == 0 && count_fd(&text, &proxy_host_id) == 0,
            "gateway ends leaked into the guest\n{text}"
        );
        drop((rpc_gateway, proxy_host));

        let (rpc_gateway, rpc_guest) = DuplexLink::pair().expect("rpc pair");
        let (proxy_host, proxy_guest) = DuplexLink::pair().expect("proxy pair");
        let ids = [
            socket_id(&rpc_gateway),
            socket_id(&rpc_guest),
            socket_id(&proxy_host),
            socket_id(&proxy_guest),
        ];
        let mut unrelated = Command::new("sleep");
        unrelated
            .arg("30")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = with_fd_spawn_lock(|| unrelated.spawn()).expect("unrelated");
        let pid = child.id().expect("unrelated pid");
        wait_until_exec_sleep(pid).await;
        let text = child_sockets(pid);
        let _ = child.start_kill();
        let _ = child.wait().await;
        for id in &ids {
            assert!(
                count_fd(&text, id) == 0,
                "unrelated child inherited {id}\n{text}"
            );
        }
        drop((rpc_gateway, rpc_guest, proxy_host, proxy_guest));
    }

    fn entry(path: &str, sid: &str) -> bookclerk_sandbox::spawn::AclJournalEntry {
        let leaf = path.trim_start_matches('/').replace(['/', '\\'], "-");
        let path = {
            #[cfg(windows)]
            {
                std::path::PathBuf::from(format!(r"C:\bookclerk-acl-test\{leaf}"))
            }
            #[cfg(not(windows))]
            {
                std::path::PathBuf::from(format!("/{leaf}"))
            }
        };
        bookclerk_sandbox::spawn::AclJournalEntry {
            path,
            package_sid: sid.to_string(),
            is_dir: true,
            propagate: false,
        }
    }

    fn host_journal(session_dir: &std::path::Path) -> std::path::PathBuf {
        pending_acl_journal_path(session_dir).expect("host journal path")
    }

    fn host_journal_tmp(session_dir: &std::path::Path) -> std::path::PathBuf {
        host_journal_paths(session_dir)
            .expect("host journal paths")
            .tmp
    }

    fn pending_sids(session_dir: &std::path::Path) -> Vec<String> {
        let bytes = std::fs::read(host_journal(session_dir)).expect("pending journal");
        let pending: Vec<serde_json::Value> = serde_json::from_slice(&bytes).expect("pending json");
        pending
            .iter()
            .map(|entry| entry["package_sid"].as_str().expect("sid").to_string())
            .collect()
    }

    /// `after_clear` runs with this thread's hook cleared.
    fn with_forced_acl_revoke(value: &str, during: impl FnOnce(), after_clear: impl FnOnce()) {
        let index = if let Some(rest) = value.strip_prefix("index:") {
            rest.parse().ok()
        } else {
            Some(0)
        };
        bookclerk_sandbox::spawn::set_test_fail_acl_revoke(index);
        struct Clear;
        impl Drop for Clear {
            fn drop(&mut self) {
                bookclerk_sandbox::spawn::set_test_fail_acl_revoke(None);
            }
        }
        let clear = Clear;
        during();
        drop(clear);
        after_clear();
    }

    #[test]
    fn failed_acl_revoke_keeps_the_session_directory_for_retry() {
        let root = tempfile::tempdir().expect("temp");
        let session = root.path().join("session-forced");
        std::fs::create_dir(&session).expect("session dir");
        let mut entries = vec![
            entry("/host/files", "S-1-15-2-111-2-3-4-5-6-7"),
            entry("/host/plugin", "S-1-15-2-222-2-3-4-5-6-7"),
        ];
        with_forced_acl_revoke(
            "1",
            || {
                let err = revoke_journal_for_session(&mut entries, &session);
                assert!(err.is_err(), "forced revoke must fail");
                assert!(session.is_dir(), "session directory stays");
                assert_eq!(
                    pending_sids(&session),
                    vec!["S-1-15-2-111-2-3-4-5-6-7".to_string()],
                    "only the entry that failed stays; later entries are still revoked"
                );
                let mut again = Vec::new();
                assert!(revoke_journal_for_session(&mut again, &session).is_err());
                assert!(
                    session.is_dir(),
                    "retry while the hook is set keeps the directory"
                );
                retry_abandoned_session_journals(root.path());
                assert!(
                    session.is_dir(),
                    "abandoned retry must not remove the directory when revoke fails"
                );
            },
            || {
                assert!(host_journal(&session).is_file());
                assert!(
                    !session.join("acl-journal-pending.json").exists(),
                    "the retry record is not inside the session directory"
                );
                retry_abandoned_session_journals(root.path());
                assert!(
                    !session.exists(),
                    "retry after the hook clears removes the directory"
                );
            },
        );
    }

    #[test]
    fn planned_acl_journal_persist_fails_before_any_grant() {
        let root = tempfile::tempdir().expect("temp");
        let session = root.path().join("session-nopersist");
        std::fs::create_dir(&session).expect("session dir");
        let tmp = host_journal_tmp(&session);
        std::fs::create_dir_all(tmp.parent().expect("journal dir")).expect("journal dir");
        std::fs::create_dir(&tmp).expect("block write");
        let err = persist_planned_acl_journal(
            &session,
            &[entry("/host/files", "S-1-15-2-111-2-3-4-5-6-7")],
        )
        .expect_err("blocked write");
        let text = err.to_string();
        assert!(
            text.contains("could not persist the ACL journal before granting package access"),
            "{text}"
        );
        assert!(
            !host_journal(&session).exists(),
            "a failed pre-grant write must not leave a partial journal"
        );
    }

    #[test]
    fn live_session_journal_is_not_reaped() {
        let root = tempfile::tempdir().expect("temp");
        let session = root.path().join("session-live");
        std::fs::create_dir(&session).expect("session dir");
        let owner = JournalOwnerLock::acquire(&session).expect("owner lock");
        persist_planned_acl_journal(
            &session,
            &[
                entry("/host/files", "S-1-15-2-111-2-3-4-5-6-7"),
                entry("/host/plugin", "S-1-15-2-222-2-3-4-5-6-7"),
            ],
        )
        .expect("pre-grant journal");
        retry_abandoned_session_journals(root.path());
        assert!(
            session.is_dir(),
            "a live owner must not be reaped just because the pre-grant journal exists"
        );
        assert!(host_journal(&session).is_file());
        assert!(
            root.path()
                .join("acl-journals")
                .join("session-live.lock")
                .is_file(),
            "the owner lock is host-only"
        );
        assert!(!session.join("acl-journal-owner.lock").exists());
        drop(owner);
        retry_abandoned_session_journals(root.path());
        assert!(
            !session.exists(),
            "once the owner lock is gone, the sweep revokes and removes the directory"
        );
        assert!(
            !root
                .path()
                .join("acl-journals")
                .join("session-live.lock")
                .exists(),
            "a successful revoke deletes the owner lock"
        );
    }

    #[test]
    fn failed_revoke_keeps_the_pregrant_journal_when_the_rewrite_fails() {
        let root = tempfile::tempdir().expect("temp");
        let session = root.path().join("session-rewrite");
        std::fs::create_dir(&session).expect("session dir");
        let planned = vec![
            entry("/host/files", "S-1-15-2-111-2-3-4-5-6-7"),
            entry("/host/plugin", "S-1-15-2-222-2-3-4-5-6-7"),
        ];
        persist_planned_acl_journal(&session, &planned).expect("pre-grant journal");
        let pregrant = std::fs::read(host_journal(&session)).expect("read");
        // The refresh writes this temp name, then renames it onto the journal.
        // A directory there makes that write fail and leaves the pre-grant file.
        std::fs::create_dir(host_journal_tmp(&session)).expect("block rewrite");
        let mut entries = vec![
            entry("/host/files", "S-1-15-2-111-2-3-4-5-6-7"),
            entry("/host/plugin", "S-1-15-2-222-2-3-4-5-6-7"),
        ];
        with_forced_acl_revoke(
            "1",
            || {
                assert!(revoke_journal_for_session(&mut entries, &session).is_err());
                assert!(
                    !entries.is_empty(),
                    "in-memory entries stay when the refresh cannot be written"
                );
                assert_eq!(
                    std::fs::read(host_journal(&session)).expect("read"),
                    pregrant,
                    "a failed rewrite must leave the pre-grant journal unchanged"
                );
                retry_abandoned_session_journals(root.path());
                assert!(
                    session.is_dir(),
                    "the sweep keeps the directory while revoke is still failing"
                );
                assert_eq!(
                    std::fs::read(host_journal(&session)).expect("read"),
                    pregrant
                );
            },
            || {
                std::fs::remove_dir(host_journal_tmp(&session)).expect("unblock");
                retry_abandoned_session_journals(root.path());
                assert!(
                    !session.exists(),
                    "once revoke can succeed, the sweep removes the session directory"
                );
            },
        );
    }

    #[test]
    fn partial_acl_revoke_retains_only_the_unrevoked_suffix() {
        let root = tempfile::tempdir().expect("temp");
        let session = root.path().join("session-partial");
        std::fs::create_dir(&session).expect("session dir");
        let mut entries = vec![
            entry("/host/files", "S-1-15-2-111-2-3-4-5-6-7"),
            entry("/host/plugin", "S-1-15-2-222-2-3-4-5-6-7"),
            entry("/host/data", "S-1-15-2-222-2-3-4-5-6-7"),
        ];
        with_forced_acl_revoke(
            "index:1",
            || {
                assert!(revoke_journal_for_session(&mut entries, &session).is_err());
                assert!(
                    entries.is_empty(),
                    "persisted failures are not left in memory"
                );
                assert_eq!(
                    pending_sids(&session),
                    vec!["S-1-15-2-222-2-3-4-5-6-7".to_string()]
                );
                assert!(
                    session.is_dir(),
                    "a partial revoke leaves the session directory in place"
                );
            },
            || {
                retry_abandoned_session_journals(root.path());
                assert!(!session.exists());
            },
        );
    }

    #[test]
    fn unreadable_pending_acl_journal_is_quarantined() {
        let root = tempfile::tempdir().expect("temp");
        let session = root.path().join("session-bad");
        std::fs::create_dir(&session).expect("session dir");
        let pending = host_journal(&session);
        let rejected = pending.with_file_name("session-bad.json.rejected");
        std::fs::create_dir_all(pending.parent().expect("journal dir")).expect("journal dir");
        std::fs::write(&pending, b"not-json").expect("pending");
        let mut entries = vec![entry("/host/files", "S-1-15-2-111-2-3-4-5-6-7")];
        let err = revoke_journal_for_session(&mut entries, &session).expect_err("unreadable");
        assert!(
            err.to_string()
                .contains("could not read the pending ACL journal"),
            "{err}"
        );
        assert_eq!(
            entries.len(),
            1,
            "caller entries stay when the record cannot be read"
        );
        assert!(!pending.exists(), "the blocking name is renamed aside");
        assert_eq!(std::fs::read(&rejected).expect("rejected"), b"not-json");
        retry_abandoned_session_journals(root.path());
        assert!(
            session.is_dir(),
            "an unreadable record does not delete the session directory"
        );
        assert_eq!(std::fs::read(&rejected).expect("rejected"), b"not-json");
        let purge = revoke_plugin_state_before_purge(root.path(), false).expect_err("refused");
        assert!(purge.contains("--discard-acl-journals"), "{purge}");
        revoke_plugin_state_before_purge(root.path(), true).expect("discard rejected");
    }

    #[test]
    fn unreadable_journal_still_persists_unrevoked_in_memory_grants() {
        let root = tempfile::tempdir().expect("temp");
        let session = root.path().join("session-keep");
        std::fs::create_dir(&session).expect("session dir");
        let pending = host_journal(&session);
        let rejected = pending.with_file_name("session-keep.json.rejected");
        std::fs::create_dir_all(pending.parent().expect("journal dir")).expect("journal dir");
        std::fs::write(&pending, b"not-json").expect("pending");
        let sid = "S-1-15-2-111-2-3-4-5-6-7";
        persist_unrevoked_acl_journal(&session, vec![entry("/host/files", sid)]);
        assert_eq!(std::fs::read(&rejected).expect("rejected"), b"not-json");
        assert_eq!(pending_sids(&session), vec![sid.to_string()]);
        assert!(
            session.is_dir(),
            "keeping the in-memory grants does not remove the session directory"
        );
    }

    #[cfg(windows)]
    #[test]
    fn drop_after_failed_revoke_rewrites_a_quarantined_journal() {
        let root = tempfile::tempdir().expect("temp");
        let session = root.path().join("session-dropbad");
        std::fs::create_dir(&session).expect("session dir");
        let pending = host_journal(&session);
        let rejected = pending.with_file_name("session-dropbad.json.rejected");
        std::fs::create_dir_all(pending.parent().expect("journal dir")).expect("journal dir");
        std::fs::write(&pending, b"not-json").expect("pending");
        let sid = "S-1-15-2-111-2-3-4-5-6-7";
        let journal = AclJournal::from_entries_for_test(
            vec![entry("/host/files", sid)],
            Some(session.clone()),
        );
        bookclerk_sandbox::spawn::set_test_fail_acl_revoke(Some(0));
        drop(journal);
        bookclerk_sandbox::spawn::set_test_fail_acl_revoke(None);
        assert_eq!(std::fs::read(&rejected).expect("rejected"), b"not-json");
        assert_eq!(pending_sids(&session), vec![sid.to_string()]);
        assert!(session.is_dir());
    }

    #[test]
    fn session_directory_journal_is_not_authoritative() {
        let root = tempfile::tempdir().expect("temp");
        let session = root.path().join("session-planted");
        std::fs::create_dir(&session).expect("session dir");
        let planted = br#"[{"path":"/etc/passwd","package_sid":"S-1-15-2-evil","is_dir":false,"propagate":false}]"#;
        let planted_path = session.join("acl-journal-pending.json");
        std::fs::write(&planted_path, planted).expect("plant");
        let nested = session.join("acl-journals");
        std::fs::create_dir(&nested).expect("nested");
        std::fs::write(nested.join("session-planted.json"), planted).expect("nested journal");
        retry_abandoned_session_journals(root.path());
        assert!(
            session.is_dir(),
            "a planted journal must not delete the session"
        );
        assert_eq!(std::fs::read(&planted_path).expect("plant"), planted);
        assert_eq!(
            std::fs::read(nested.join("session-planted.json")).expect("nested"),
            planted
        );

        persist_planned_acl_journal(
            &session,
            &[entry("/host/files", "S-1-15-2-111-2-3-4-5-6-7")],
        )
        .expect("host journal");
        let mut entries = vec![entry("/host/plugin", "S-1-15-2-222-2-3-4-5-6-7")];
        with_forced_acl_revoke(
            "1",
            || {
                assert!(revoke_journal_for_session(&mut entries, &session).is_err());
                let sids = pending_sids(&session);
                assert_eq!(
                    sids,
                    vec!["S-1-15-2-111-2-3-4-5-6-7".to_string()],
                    "the failing entry stays; the later grant is still revoked"
                );
                assert_eq!(
                    std::fs::read(&planted_path).expect("plant"),
                    planted,
                    "revoke must not read or rewrite the session-directory file"
                );
                retry_abandoned_session_journals(root.path());
                assert!(session.is_dir());
            },
            || {
                std::fs::remove_file(&planted_path).expect("gateway deletes its copy");
                retry_abandoned_session_journals(root.path());
                assert!(
                    !session.exists(),
                    "deleting a file inside the session directory must not skip recovery"
                );
                assert!(!host_journal(&session).exists());
            },
        );
    }

    #[test]
    fn session_dir_guard_follows_the_host_journal_only() {
        let root = tempfile::tempdir().expect("temp");
        let planted = root.path().join("session-guard-planted");
        std::fs::create_dir(&planted).expect("session dir");
        std::fs::write(planted.join("acl-journal-pending.json"), b"[]").expect("plant");
        {
            let _guard = SessionDirGuard(Some(planted.clone()));
        }
        assert!(
            !planted.exists(),
            "a file inside the session directory is not the retry record"
        );

        let kept = root.path().join("session-guard-kept");
        std::fs::create_dir(&kept).expect("session dir");
        persist_planned_acl_journal(&kept, &[entry("/host/files", "S-1-15-2-111-2-3-4-5-6-7")])
            .expect("host journal");
        {
            let mut guard = SessionDirGuard(Some(kept.clone()));
            assert!(guard.disarm().is_some());
        }
        assert!(
            kept.is_dir(),
            "disarm is what keeps the directory after a failed revoke"
        );
        {
            let _guard = SessionDirGuard(Some(kept.clone()));
        }
        assert!(
            !kept.exists(),
            "a successful revoke removes the directory even when the journal file remains"
        );
        assert!(host_journal(&kept).is_file());
    }

    #[test]
    fn journal_rejects_a_foreign_sid_and_a_unc_path() {
        let root = tempfile::tempdir().expect("temp");
        let session = root.path().join("session-foreign");
        std::fs::create_dir(&session).expect("session dir");
        let pending = host_journal(&session);
        std::fs::create_dir_all(pending.parent().expect("journal dir")).expect("journal dir");
        let body = br#"[{"path":"\\\\server\\share\\docs","package_sid":"S-1-5-32-544","is_dir":true,"propagate":false}]"#;
        std::fs::write(&pending, body).expect("pending");
        let mut entries = vec![entry("/host/files", "S-1-15-2-111-2-3-4-5-6-7")];
        let err = revoke_journal_for_session(&mut entries, &session).expect_err("rejected");
        let text = err.to_string();
        assert!(
            text.contains("could not read the pending ACL journal"),
            "{text}"
        );
        assert!(
            text.contains("S-1-5-32-544") || text.contains("server"),
            "{text}"
        );
        assert_eq!(
            entries.len(),
            1,
            "caller entries stay when the record is rejected"
        );
        let rejected = pending.with_file_name("session-foreign.json.rejected");
        assert!(!pending.exists());
        assert_eq!(std::fs::read(&rejected).expect("rejected"), body);
        retry_abandoned_session_journals(root.path());
        assert!(session.is_dir(), "a rejected record is not revoked");
        assert_eq!(std::fs::read(&rejected).expect("rejected"), body);
    }

    #[test]
    fn persist_names_a_unc_device_or_well_known_sid() {
        let root = tempfile::tempdir().expect("temp");
        let session = root.path().join("session-unc");
        std::fs::create_dir(&session).expect("session dir");
        let sid = "S-1-15-2-111-2-3-4-5-6-7";
        for path in [
            r"\\nas\books",
            r"\\?\UNC\server\share",
            r"\\.\PhysicalDrive0",
        ] {
            let err = persist_planned_acl_journal(
                &session,
                &[bookclerk_sandbox::spawn::AclJournalEntry {
                    path: std::path::PathBuf::from(path),
                    package_sid: sid.to_string(),
                    is_dir: true,
                    propagate: false,
                }],
            )
            .expect_err("rejected path");
            let text = err.to_string();
            assert!(text.contains(path), "error should name {path}: {text}");
            assert!(
                !host_journal(&session).exists(),
                "a rejected plan must not write a journal"
            );
        }
        for sid in ["S-1-15-2-1", "S-1-15-2-2"] {
            let err = persist_planned_acl_journal(&session, &[entry("/host/files", sid)])
                .expect_err("well-known group SID");
            assert!(err.to_string().contains(sid), "{err}");
        }
    }

    #[test]
    fn held_owner_lock_without_a_journal_is_not_unlinked() {
        let root = tempfile::tempdir().expect("temp");
        let session = root.path().join("session-openlock");
        std::fs::create_dir(&session).expect("session dir");
        let owner = JournalOwnerLock::acquire(&session).expect("owner lock");
        let lock_path = root
            .path()
            .join("acl-journals")
            .join("session-openlock.lock");
        retry_abandoned_session_journals(root.path());
        assert!(
            lock_path.is_file(),
            "a held lock with no journal is not an orphan"
        );
        drop(owner);
        retry_abandoned_session_journals(root.path());
        assert!(
            !lock_path.exists(),
            "once released, a lock with no journal is removed"
        );
    }

    #[test]
    fn purge_distinguishes_a_live_journal_from_a_failed_revoke() {
        let root = tempfile::tempdir().expect("temp");
        let session = root.path().join("session-livepurge");
        std::fs::create_dir(&session).expect("session dir");
        let owner = JournalOwnerLock::acquire(&session).expect("owner lock");
        persist_planned_acl_journal(
            &session,
            &[entry("/host/files", "S-1-15-2-111-2-3-4-5-6-7")],
        )
        .expect("journal");
        let live = revoke_plugin_state_before_purge(root.path(), false).expect_err("live");
        assert!(live.contains("live session"), "{live}");
        assert!(session.is_dir());
        assert!(host_journal(&session).is_file());
        drop(owner);

        with_forced_acl_revoke(
            "1",
            || {
                let failed =
                    revoke_plugin_state_before_purge(root.path(), false).expect_err("retry");
                assert!(
                    failed.contains("still has an ACL journal after revoke"),
                    "{failed}"
                );
                assert!(!failed.contains("live session"), "{failed}");
                assert!(session.is_dir());
            },
            || {
                revoke_plugin_state_before_purge(root.path(), false).expect("revoked");
                assert!(!session.exists());
            },
        );
    }

    #[test]
    fn startup_sweep_retries_journals_under_plugin_state() {
        let root = tempfile::tempdir().expect("temp");
        let state = root.path().join("plugin-state").join("pk-test");
        let session = state.join("session-startup");
        std::fs::create_dir_all(&session).expect("session dir");
        persist_planned_acl_journal(
            &session,
            &[entry("/host/files", "S-1-15-2-111-2-3-4-5-6-7")],
        )
        .expect("journal");
        retry_abandoned_acl_journals(root.path());
        assert!(!session.exists());
        assert!(!host_journal(&session).exists());
    }

    #[test]
    fn empty_acl_journal_revoke_succeeds_while_the_hook_is_set() {
        with_forced_acl_revoke(
            "1",
            || {
                let mut entries = Vec::new();
                bookclerk_sandbox::spawn::revoke_acl_journal_retain(&mut entries)
                    .expect("empty journal is already revoked");
                assert!(entries.is_empty());
            },
            || {},
        );
    }
}
