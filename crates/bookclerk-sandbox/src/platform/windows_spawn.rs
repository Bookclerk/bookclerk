//! Windows AppContainer spawn.
//!
//! Windows cannot confine a process after it has started. Isolation is granted
//! at `CreateProcess` by giving the child a token with an AppContainer SID and
//! named capability SIDs, then ACLing the **explicit** policy paths it may reach.
//!
//! # Security model
//!
//! - A normal AppContainer already receives limited read/execute access to
//!   selected OS resources through existing ACLs such as ALL APPLICATION
//!   PACKAGES. Loading `cmd.exe` or runtime DLLs from System32 is **not** the
//!   same as Bookclerk granting the guest access to System32.
//! - Bookclerk must **never** call `SetNamedSecurityInfo` / `grant_to_package`
//!   (or equivalents) on OS-managed trees (Windows, System32, WinSxS, Program
//!   Files, …). Writes under those roots are rejected before any ACL API.
//! - AppContainers run at low integrity; effective access is the intersection of
//!   the user’s rights and the Package SID’s rights (defense in depth).
//! - Every isolated launch gets a **unique** AppContainer profile/SID. Sharing a
//!   Package SID across concurrent jobs would merge ACL allowlists and make
//!   `REVOKE_ACCESS` tear down another job’s grants.
//! - Descendants inherit the AppContainer token and are placed in a kill-on-close
//!   Job Object so they cannot outlive profile cleanup.
//!
//! # `allow_exec` on Windows
//!
//! [`Policy::allow_exec`](crate::Policy::allow_exec) is **not** separately
//! enforceable at CreateProcess: AppContainer does not provide a Landlock-style
//! exec allowlist. Guests can still start other executables that the OS and
//! ACL allowlist make reachable. Treat `allow_exec = false` as advisory on
//! Windows; path ACLs and low integrity remain the boundary.
//!
//! # Child process creation
//!
//! There is no extra Win32 switch that forbids `CreateProcess` inside the
//! container. Descendants stay in the same AppContainer and Job Object; when
//! the primary guest exits (or the job handle closes), the tree is terminated
//! before the profile is deleted.

#![cfg_attr(windows, allow(unsafe_code))] // Win32 ACL revoke uses raw SID/ACL APIs.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::{NetPolicy, Policy, SandboxError};

/// Pure AppContainer launch plan (capabilities only — no profile side effects).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppContainerLaunch {
    /// Sanitized diagnostics stem derived from the policy label (not a moniker).
    pub label_stem: String,
    /// Named capability SIDs to grant (well-known capability names).
    pub capability_names: Vec<&'static str>,
}

/// Map a confinement [`Policy`] into AppContainer network capabilities.
///
/// This is pure: it does **not** create or ensure an AppContainer profile.
/// Create a profile with [`AppContainerSession::create`] (or attach a host-owned
/// one) before [`run_appcontainer`].
///
/// | [`NetPolicy`] | Capabilities |
/// | --- | --- |
/// | [`Deny`](NetPolicy::Deny) | _(none)_ |
/// | [`Outbound`](NetPolicy::Outbound) | `internetClient` |
/// | [`LocalIpc`](NetPolicy::LocalIpc) | _(none)_: loopback inside one container needs no capability |
/// | [`Full`](NetPolicy::Full) | `internetClient`, `internetClientServer`, `privateNetworkClientServer` |
#[must_use]
pub fn plan_appcontainer(policy: &Policy) -> AppContainerLaunch {
    AppContainerLaunch {
        label_stem: label_stem_for_diagnostics(policy.label()),
        capability_names: capability_names_for(policy.net_policy()),
    }
}

/// Sanitize a policy label into a diagnostics-friendly stem (not a full moniker).
///
/// Prefer [`unique_profile_moniker`] for CreateAppContainerProfile names.
#[must_use]
pub fn profile_name_for_label(label: &str) -> String {
    label_stem_for_diagnostics(label)
}

/// Sanitizes a policy label into a lowercase AppContainer moniker stem (`guest` if empty).
fn label_stem_for_diagnostics(label: &str) -> String {
    let mut out = String::new();
    for ch in label.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if ch == '.' || ch == '-' || ch == '_' || ch == ':' {
            out.push('.');
        }
    }
    while out.contains("..") {
        out = out.replace("..", ".");
    }
    let trimmed = out.trim_matches('.').to_string();
    if trimmed.is_empty() {
        "guest".to_string()
    } else {
        trimmed
    }
}

/// Build a collision-resistant AppContainer profile moniker (≤ 64 characters).
///
/// Format: `bc.<sanitized-label-stem>.<16 hex random>`. Concurrent launches with
/// the same policy label always receive distinct Package SIDs.
#[must_use]
pub fn unique_profile_moniker(label: &str) -> String {
    use rand::Rng;

    let mut bytes = [0u8; 8];
    rand::rng().fill_bytes(&mut bytes);
    let suffix: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    // "bc." + stem + "." + 16 hex ≤ 64
    const PREFIX: &str = "bc.";
    let budget = 64usize
        .saturating_sub(PREFIX.len())
        .saturating_sub(1)
        .saturating_sub(suffix.len());
    let mut stem = label_stem_for_diagnostics(label);
    if stem.len() > budget {
        stem.truncate(budget);
        stem = stem.trim_end_matches('.').to_string();
    }
    if stem.is_empty() {
        stem = "guest".to_string();
        if stem.len() > budget {
            stem.truncate(budget);
        }
    }
    format!("{PREFIX}{stem}.{suffix}")
}

/// Win32 capability SIDs granted for the requested network policy.
fn capability_names_for(net: NetPolicy) -> Vec<&'static str> {
    match net {
        // Loopback between processes of one container needs no capability, and
        // `privateNetworkClientServer` would open the local network as well.
        NetPolicy::Deny | NetPolicy::LocalIpc => Vec::new(),
        NetPolicy::Outbound => vec!["internetClient"],
        NetPolicy::Full => vec![
            "internetClient",
            "internetClientServer",
            "privateNetworkClientServer",
        ],
    }
}

/// Owned AppContainer profile for one isolated launch.
///
/// When [`delete_on_drop`](Self::delete_on_drop) is true (the default for
/// [`Self::create`]), dropping the session deletes the profile after the guest
/// and its Job Object have exited. Host-owned sessions created for long-lived
/// plugins use [`Self::attach`] so the jail does not delete the profile.
#[derive(Debug)]
pub struct AppContainerSession {
    /// CreateAppContainerProfile moniker (`bc.<stem>.<hex>`).
    profile_name: String,
    /// Package SID string used in pipe DACLs and process attributes.
    package_sid: String,
    /// When true, `Drop` deletes the profile after the guest and job object exit.
    delete_on_drop: bool,
}

impl AppContainerSession {
    /// Create a fresh profile with a unique moniker derived from `label`.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub fn create(label: &str) -> Result<Self, SandboxError> {
        let profile_name = unique_profile_moniker(label);
        Self::ensure_named(&profile_name, label, true)
    }

    /// Open (ensure) an existing profile without taking deletion ownership.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub fn attach(profile_name: &str) -> Result<Self, SandboxError> {
        Self::ensure_named(profile_name, profile_name, false)
    }

    /// Profile moniker passed to CreateAppContainerProfile.
    #[must_use]
    pub fn profile_name(&self) -> &str {
        &self.profile_name
    }

    /// Package SID as an SDDL string.
    #[must_use]
    pub fn package_sid(&self) -> &str {
        &self.package_sid
    }

    /// Whether [`Drop`] will call DeleteAppContainerProfile.
    #[must_use]
    pub fn delete_on_drop(&self) -> bool {
        self.delete_on_drop
    }

    /// Profile folder and its `Temp` directory, when Windows can resolve them.
    ///
    /// These are the paths the jail grants for the launch. The host journal
    /// revokes them after the jail process is gone.
    #[cfg(windows)]
    #[must_use]
    pub fn profile_directories(&self) -> Vec<PathBuf> {
        use rappct::AppContainerProfile;
        use rappct::AppContainerSid;

        let profile = AppContainerProfile {
            name: self.profile_name.clone(),
            sid: AppContainerSid::from_sddl(&self.package_sid),
        };
        match profile.folder_path() {
            Ok(folder) => {
                let temp = folder.join("Temp");
                vec![folder, temp]
            }
            Err(err) => {
                tracing::debug!(
                    profile = %self.profile_name,
                    error = %err,
                    "AppContainer profile folder is not available for the ACL journal"
                );
                Vec::new()
            }
        }
    }

    /// Relinquish deletion ownership (e.g. transfer to another owner).
    pub fn disarm_delete(&mut self) {
        self.delete_on_drop = false;
    }

    /// Take deletion ownership (DeleteAppContainerProfile on drop).
    pub fn arm_delete(&mut self) {
        self.delete_on_drop = true;
    }

    /// Creates or opens a named AppContainer profile and records deletion ownership.
    fn ensure_named(
        profile_name: &str,
        display_label: &str,
        delete_on_drop: bool,
    ) -> Result<Self, SandboxError> {
        #[cfg(windows)]
        {
            use rappct::AppContainerProfile;

            if profile_name.len() > 64 {
                return Err(SandboxError::Backend {
                    label: display_label.to_string(),
                    backend: "appcontainer",
                    detail: format!(
                        "AppContainer profile name exceeds 64 characters ({})",
                        profile_name.len()
                    ),
                });
            }
            // CreateAppContainerProfile / DeleteAppContainerProfile are not
            // thread-safe. Overlapping launches (the lifecycle churn's four
            // concurrent sessions, plus each jail's attach) must queue on the
            // same mutex as DACL updates. The lock covers only this call:
            // holding it across jail-ready would deadlock the jail's attach.
            emit_spawn_line(&format!(
                "bookclerk-spawn: appcontainer profile create begin name={profile_name}"
            ));
            let profile = {
                let _lock = acl_api_lock();
                AppContainerProfile::ensure(
                    profile_name,
                    &format!("Bookclerk {display_label}"),
                    Some("Bookclerk plugin / media guest AppContainer"),
                )
            }
            .map_err(|err| SandboxError::Backend {
                label: display_label.to_string(),
                backend: "appcontainer",
                detail: format!("CreateAppContainerProfile failed: {err}"),
            })?;
            emit_spawn_line(&format!(
                "bookclerk-spawn: appcontainer profile create end name={profile_name}"
            ));
            Ok(Self {
                profile_name: profile_name.to_string(),
                package_sid: profile.sid.as_string().to_string(),
                delete_on_drop,
            })
        }
        #[cfg(not(windows))]
        {
            let _ = (profile_name, display_label, delete_on_drop);
            Err(SandboxError::Backend {
                label: display_label.to_string(),
                backend: "appcontainer",
                detail: "AppContainer profiles require Windows".to_string(),
            })
        }
    }

    #[cfg(windows)]
    /// Deletes the AppContainer profile via rappct; logs warnings on failure.
    fn delete_profile(&self) {
        use rappct::AppContainerProfile;
        use rappct::AppContainerSid;

        let profile = AppContainerProfile {
            name: self.profile_name.clone(),
            sid: AppContainerSid::from_sddl(&self.package_sid),
        };
        emit_spawn_line(&format!(
            "bookclerk-spawn: appcontainer profile delete begin name={}",
            self.profile_name
        ));
        let deleted = {
            let _lock = acl_api_lock();
            profile.delete()
        };
        emit_spawn_line(&format!(
            "bookclerk-spawn: appcontainer profile delete end name={}",
            self.profile_name
        ));
        if let Err(err) = deleted {
            tracing::warn!(
                profile = %self.profile_name,
                error = %err,
                "failed to delete AppContainer profile"
            );
        }
    }
}

impl Drop for AppContainerSession {
    fn drop(&mut self) {
        if self.delete_on_drop {
            #[cfg(windows)]
            self.delete_profile();
        }
    }
}

/// RAII guard that revokes a temporary Package-SID ACE on drop.
///
/// With a per-launch Package SID, `REVOKE_ACCESS` removes only this launch’s
/// trustee ACEs on the path (not another job’s grants).
#[derive(Debug)]
pub struct AclGrant {
    #[cfg(windows)]
    /// Filesystem path covered by the temporary ACE.
    path: PathBuf,
    #[cfg(windows)]
    /// Package SID trustee written into the DACL.
    package_sid: String,
    #[cfg(windows)]
    /// Whether `path` was a directory at grant time (affects revoke inheritance).
    is_dir: bool,
    #[cfg(windows)]
    /// When true, revoke uses `SetSecurityInfo`, which propagates inheritable
    /// ACEs onto existing children. Ancestor traverse grants set this false and
    /// revoke with `SetKernelObjectSecurity` so a broad parent (`%TEMP%`, a
    /// build tree) is not walked while `Local\bookclerk-dacl-tx` is held.
    propagate: bool,
    /// False for ambient OS runtime paths where no ACE was written.
    #[cfg(windows)]
    active: bool,
}

impl AclGrant {
    /// Path this grant covers.
    #[must_use]
    pub fn path(&self) -> &Path {
        #[cfg(windows)]
        {
            &self.path
        }
        #[cfg(not(windows))]
        {
            Path::new("")
        }
    }

    /// Whether an ACE was actually written (false for ambient OS skips).
    #[must_use]
    pub fn is_active(&self) -> bool {
        #[cfg(windows)]
        {
            self.active
        }
        #[cfg(not(windows))]
        {
            false
        }
    }
}

impl Drop for AclGrant {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            if !self.active {
                return;
            }
            if let Err(err) =
                revoke_package_access(&self.path, &self.package_sid, self.is_dir, self.propagate)
            {
                tracing::warn!(
                    path = %self.path.display(),
                    error = %err,
                    "failed to revoke AppContainer ACL grant"
                );
            }
        }
    }
}

/// One planned DACL mutation for a session's package SID.
///
/// The host builds this from the spec it already handed to the jail. Revoke
/// matches only `package_sid`, so a second live session on the same path keeps
/// its grant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AclJournalEntry {
    /// Filesystem path the jail was going to ACE.
    pub path: PathBuf,
    /// Package SID trustee. Revoke removes only this trustee.
    pub package_sid: String,
    /// Directory at grant time. Selects the revoke inheritance flag.
    pub is_dir: bool,
    /// `true` for inheritable leaf grants (`SetSecurityInfo` on revoke).
    /// Ancestor traverse is `false` (`SetKernelObjectSecurity`).
    pub propagate: bool,
}

/// Planned ACL mutations for one sibling, derived from `spec`.
///
/// Ambient OS paths are omitted. `profile_dirs` are extra inheritable write
/// grants (the AppContainer folder and `Temp`). Ancestor traverse entries use
/// `propagate = false`.
#[must_use]
pub fn plan_acl_journal(
    spec: &crate::Spec,
    package_sid: &str,
    program: Option<&Path>,
    profile_dirs: &[PathBuf],
) -> Vec<AclJournalEntry> {
    let mut entries = Vec::new();
    let mut granted = std::collections::HashSet::new();
    let mut allowlisted = Vec::new();

    for path in &spec.writes {
        if is_os_managed_path(path) || !granted.insert(path.clone()) {
            continue;
        }
        let is_dir = path.is_dir();
        allowlisted.push(path.clone());
        entries.push(AclJournalEntry {
            path: path.clone(),
            package_sid: package_sid.to_string(),
            is_dir,
            propagate: is_dir,
        });
    }
    for path in &spec.reads {
        if is_os_managed_path(path) || !granted.insert(path.clone()) {
            continue;
        }
        let is_dir = path.is_dir();
        allowlisted.push(path.clone());
        entries.push(AclJournalEntry {
            path: path.clone(),
            package_sid: package_sid.to_string(),
            is_dir,
            propagate: is_dir,
        });
    }

    let mut seen_ancestors = std::collections::HashSet::new();
    for path in &allowlisted {
        for ancestor in ancestor_directories(path) {
            if !seen_ancestors.insert(ancestor.clone()) || is_os_managed_path(&ancestor) {
                continue;
            }
            entries.push(AclJournalEntry {
                path: ancestor,
                package_sid: package_sid.to_string(),
                is_dir: true,
                propagate: false,
            });
        }
    }

    if let Some(program) = program {
        if !is_os_managed_path(program) && granted.insert(program.to_path_buf()) {
            entries.push(AclJournalEntry {
                path: program.to_path_buf(),
                package_sid: package_sid.to_string(),
                is_dir: false,
                propagate: false,
            });
        }
    }

    for path in profile_dirs {
        if !granted.insert(path.clone()) {
            continue;
        }
        entries.push(AclJournalEntry {
            path: path.clone(),
            package_sid: package_sid.to_string(),
            is_dir: true,
            propagate: true,
        });
    }
    entries
}

/// Revoke every entry. A missing path is success. A second call is a no-op
/// for SIDs that are already gone.
///
/// # Errors
///
/// Returns [`SandboxError::Backend`] when a present path cannot be updated.
pub fn revoke_acl_journal(entries: &[AclJournalEntry]) -> Result<(), SandboxError> {
    let mut owned = entries.to_vec();
    revoke_acl_journal_retain(&mut owned)
}

/// Revoke every entry, including the ones after a failure.
///
/// On success `entries` is empty. On failure it keeps only the entries whose
/// revoke failed. Later entries are still attempted, so one path that always
/// denies `WRITE_DAC` does not pin the rest of the journal. A missing path
/// counts as already revoked and is not retained.
///
/// # Errors
///
/// Returns the first [`SandboxError::Backend`]. [`set_test_fail_acl_revoke`]
/// forces one index to fail before any Win32 call. That hook is thread-local
/// and is not read from the environment.
pub fn revoke_acl_journal_retain(entries: &mut Vec<AclJournalEntry>) -> Result<(), SandboxError> {
    let mut kept = Vec::new();
    let mut first_err: Option<SandboxError> = None;
    for (index, entry) in entries.iter().enumerate() {
        if forced_acl_revoke_index() == Some(index) {
            if first_err.is_none() {
                first_err = Some(SandboxError::Backend {
                    label: "appcontainer".into(),
                    backend: "appcontainer",
                    detail: "test ACL revoke failure".into(),
                });
            }
            kept.push(entry.clone());
            continue;
        }
        #[cfg(windows)]
        if entry.path.exists() {
            if let Err(err) = revoke_package_access(
                &entry.path,
                &entry.package_sid,
                entry.is_dir,
                entry.propagate,
            ) {
                if first_err.is_none() {
                    first_err = Some(err);
                }
                kept.push(entry.clone());
                continue;
            }
        }
    }
    *entries = kept;
    match first_err {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

thread_local! {
    /// Thread-local revoke failure. `Some(index)` fails that entry and continues
    /// with the rest. Defaults to off. Not consulted from the environment, so a
    /// leaked `BOOKCLERK_TEST_FAIL_ACL_REVOKE` cannot fail production cleanup.
    static TEST_FAIL_ACL_REVOKE: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// Fail one journal entry on this thread, then continue with the rest.
///
/// `None` clears the hook. Production hosts do not call this. The value is
/// not taken from the environment.
pub fn set_test_fail_acl_revoke(index: Option<usize>) {
    TEST_FAIL_ACL_REVOKE.with(|slot| slot.set(index));
}

/// Index this thread should fail, when a test has armed the hook.
fn forced_acl_revoke_index() -> Option<usize> {
    TEST_FAIL_ACL_REVOKE.with(|slot| slot.get())
}

/// Replace the DACL on `path` with a protected ACL for Administrators, SYSTEM,
/// and the owner. Inheritance from the parent is blocked.
///
/// # Errors
///
/// Returns [`SandboxError::Backend`] when the security descriptor cannot be
/// built or applied. Non-Windows hosts succeed without changing permissions.
pub fn protect_host_journal_dir(path: &Path) -> Result<(), SandboxError> {
    #[cfg(windows)]
    {
        protect_host_journal_dir_windows(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Ok(())
    }
}

/// Replace the directory DACL with a protected ACL for Administrators, SYSTEM,
/// and the owner. Inheritance from the parent is blocked.
#[cfg(windows)]
fn protect_host_journal_dir_windows(path: &Path) -> Result<(), SandboxError> {
    use std::os::windows::ffi::OsStrExt;

    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SetNamedSecurityInfoW,
        SDDL_REVISION_1, SE_FILE_OBJECT,
    };
    use windows::Win32::Security::{
        GetSecurityDescriptorDacl, ACL, DACL_SECURITY_INFORMATION,
        PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
    };

    // P = protected (do not inherit). BA/SY/OW = Administrators, SYSTEM, owner.
    let sddl: Vec<u16> = "D:P(A;OICI;FA;;;BA)(A;OICI;FA;;;SY)(A;OICI;FA;;;OW)"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let path_w: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let fail = |detail: String| SandboxError::Backend {
        label: "appcontainer".into(),
        backend: "appcontainer",
        detail,
    };
    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR(std::ptr::null_mut());
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl.as_ptr()),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
        .map_err(|err| fail(format!("journal directory SDDL failed: {err}")))?;
        let mut present = windows::core::BOOL(0);
        let mut defaulted = windows::core::BOOL(0);
        let mut dacl: *mut ACL = std::ptr::null_mut();
        if let Err(err) = GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted) {
            let _ = LocalFree(Some(HLOCAL(sd.0)));
            return Err(fail(format!("journal directory DACL missing: {err}")));
        }
        if !present.as_bool() || dacl.is_null() {
            let _ = LocalFree(Some(HLOCAL(sd.0)));
            return Err(fail(
                "journal directory security descriptor has no DACL".into(),
            ));
        }
        let status = SetNamedSecurityInfoW(
            PCWSTR(path_w.as_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(dacl.cast_const()),
            None,
        );
        let _ = LocalFree(Some(HLOCAL(sd.0)));
        if status.0 != 0 {
            return Err(fail(format!(
                "SetNamedSecurityInfoW(journal directory) failed: {status:?}"
            )));
        }
    }
    Ok(())
}

/// Grant the Package SID access to `path` for one RPC / spawn allowlist entry.
///
/// When `write` is true the ACE includes generic write; otherwise read+execute.
/// The returned [`AclGrant`] revokes the ACE on drop.
///
/// Ambient OS runtime paths: read grants are no-ops (OS ALL APPLICATION PACKAGES
/// already covers them); write grants fail closed without calling an ACL API.
///
/// # Errors
///
/// Returns an error when the operation fails.
pub fn grant_path_access(
    package_sid: &str,
    path: &Path,
    write: bool,
) -> Result<AclGrant, SandboxError> {
    #[cfg(windows)]
    {
        match classify_acl_path(path) {
            AclPathClass::AmbientOsRuntime if write => {
                return Err(SandboxError::Backend {
                    label: "appcontainer".to_string(),
                    backend: "appcontainer",
                    detail: format!(
                        "refusing ACL write grant under OS-managed path {}",
                        path.display()
                    ),
                });
            }
            AclPathClass::AmbientOsRuntime => {
                tracing::debug!(
                    path = %path.display(),
                    "skipping AppContainer ACL grant on ambient OS runtime path"
                );
                return Ok(AclGrant {
                    path: path.to_path_buf(),
                    package_sid: package_sid.to_string(),
                    is_dir: path.is_dir(),
                    propagate: false,
                    active: false,
                });
            }
            AclPathClass::Explicit => {}
        }
        grant_package_access(package_sid, path, write)?;
        Ok(AclGrant {
            path: path.to_path_buf(),
            package_sid: package_sid.to_string(),
            is_dir: path.is_dir(),
            // Directory grants from `grant_to_package` are inheritable.
            propagate: path.is_dir(),
            active: true,
        })
    }
    #[cfg(not(windows))]
    {
        let _ = (package_sid, path, write);
        Err(SandboxError::Backend {
            label: "appcontainer".to_string(),
            backend: "appcontainer",
            detail: "ACL grants require Windows".to_string(),
        })
    }
}

/// Spawn `program` inside an AppContainer derived from `policy`, proxy stdio,
/// and return the child's exit code.
///
/// When `session` is `None`, a unique profile is created for this launch and
/// deleted after the process tree exits. When `Some`, the caller owns the
/// profile (typical for long-lived plugin guests).
///
/// Stdio is proxied (not inherited) because Win32 AppContainer launch via
/// `CreateProcess` with extended attributes does not reliably inherit the
/// launcher's redirected pipes; the jail process sits in the middle and copies
/// bytes until the guest exits.
///
/// # Errors
///
/// Returns [`SandboxError::Backend`] when the profile, ACLs, or CreateProcess
/// step fails. On non-Windows hosts this always fails.
pub fn run_appcontainer(
    policy: &Policy,
    program: &Path,
    args: &[OsString],
    session: Option<&AppContainerSession>,
) -> Result<u32, SandboxError> {
    run_appcontainer_with_handoff(policy, program, args, session, None)
}

/// [`run_appcontainer`] plus an optional host [`crate::JailHandoff`] of inherited handles.
///
/// # Errors
///
/// Returns [`SandboxError::Backend`] when the profile, ACLs, or CreateProcess
/// step fails. On non-Windows hosts this always fails.
pub fn run_appcontainer_with_handoff(
    policy: &Policy,
    program: &Path,
    args: &[OsString],
    session: Option<&AppContainerSession>,
    handoff: Option<&crate::JailHandoff>,
) -> Result<u32, SandboxError> {
    #[cfg(windows)]
    {
        run_appcontainer_windows(policy, program, args, session, handoff)
    }
    #[cfg(not(windows))]
    {
        let _ = (program, args, session, handoff);
        let _ = plan_appcontainer(policy);
        Err(SandboxError::Backend {
            label: policy.label().to_string(),
            backend: "appcontainer",
            detail: "AppContainer CreateProcess is only available on Windows".to_string(),
        })
    }
}

/// Launch without an AppContainer, inheriting the host-duplicated handoff handles.
///
/// Used when `[plugins].isolation = off` on Windows: the jail is still the
/// sole `CreateProcess` so `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` can name the
/// session links. There is no package SID and no ACL mutation.
///
/// # Errors
///
/// Returns [`SandboxError::Backend`] when CreateProcess fails. On non-Windows
/// hosts this always fails.
pub fn run_unconfined_with_handoff(
    program: &Path,
    args: &[OsString],
    handoff: &crate::JailHandoff,
) -> Result<u32, SandboxError> {
    #[cfg(windows)]
    {
        run_unconfined_windows(program, args, handoff)
    }
    #[cfg(not(windows))]
    {
        let _ = (program, args, handoff);
        Err(SandboxError::Backend {
            label: "unconfined".to_string(),
            backend: "appcontainer",
            detail: "Windows handle handoff is only available on Windows".to_string(),
        })
    }
}

/// Whether `path` sits under an OS-managed tree where Bookclerk must never
/// mutate DACLs.
#[cfg(windows)]
#[must_use]
pub fn is_os_managed_path(path: &Path) -> bool {
    matches!(classify_acl_path(path), AclPathClass::AmbientOsRuntime)
}

/// Is os managed path.
#[cfg(not(windows))]
#[must_use]
pub fn is_os_managed_path(_path: &Path) -> bool {
    false
}

#[cfg(windows)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// Classifies a path for ACL grant policy (OS-managed vs explicit policy).
enum AclPathClass {
    /// Windows / System32 / WinSxS / Program Files / … — never mutate ACLs.
    AmbientOsRuntime,
    /// Explicit policy/user path — ACL grants are Bookclerk’s responsibility.
    Explicit,
}

#[cfg(windows)]
/// Classifies `path` as OS-managed or explicit; fail-closed to OS-managed when roots cannot be resolved.
fn classify_acl_path(path: &Path) -> AclPathClass {
    let candidate = normalize_path(path);
    let roots = match os_managed_roots_or_err() {
        Ok(r) => r,
        // Fail closed: treat every path as OS-managed so ACL APIs are not called.
        Err(_) => return AclPathClass::AmbientOsRuntime,
    };
    for root in roots {
        if path_is_within(&candidate, &root) {
            return AclPathClass::AmbientOsRuntime;
        }
    }
    AclPathClass::Explicit
}

/// Known OS roots from system / Known Folder APIs (env vars are not authoritative).
///
/// Failure to resolve critical roots is fail-closed for ACL mutation.
#[cfg(windows)]
fn os_managed_roots_or_err() -> Result<Vec<PathBuf>, SandboxError> {
    use windows::Win32::UI::Shell::{
        FOLDERID_ProgramData, FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86,
        SHGetKnownFolderPath, KF_FLAG_DEFAULT,
    };

    let mut roots = Vec::new();
    let win = windows_directory().ok_or_else(|| SandboxError::Backend {
        label: "appcontainer".into(),
        backend: "appcontainer",
        detail: "GetWindowsDirectoryW failed; refusing ACL mutation without OS roots".into(),
    })?;
    push_unique_root(&mut roots, &win);
    push_unique_root(&mut roots, &win.join("System32"));
    push_unique_root(&mut roots, &win.join("SysWOW64"));
    push_unique_root(&mut roots, &win.join("WinSxS"));
    if let Some(sys) = system_directory() {
        push_unique_root(&mut roots, &sys);
    }
    unsafe {
        for folder in [
            &FOLDERID_ProgramFiles,
            &FOLDERID_ProgramFilesX86,
            &FOLDERID_ProgramData,
        ] {
            if let Ok(pwstr) = SHGetKnownFolderPath(folder, KF_FLAG_DEFAULT, None) {
                if !pwstr.is_null() {
                    if let Ok(s) = pwstr.to_string() {
                        let path = PathBuf::from(s);
                        if *folder == FOLDERID_ProgramData {
                            push_unique_root(&mut roots, &path.join("Microsoft"));
                        } else {
                            push_unique_root(&mut roots, &path);
                        }
                    }
                    windows::Win32::System::Com::CoTaskMemFree(Some(pwstr.0.cast()));
                }
            }
        }
    }

    if roots.is_empty() {
        return Err(SandboxError::Backend {
            label: "appcontainer".into(),
            backend: "appcontainer",
            detail: "no OS-managed roots resolved; refusing ACL mutation".into(),
        });
    }
    Ok(roots)
}

#[cfg(windows)]
/// Resolves the Windows directory via `GetWindowsDirectoryW`.
fn windows_directory() -> Option<PathBuf> {
    use windows::Win32::System::SystemInformation::GetWindowsDirectoryW;
    let mut buf = [0u16; 512];
    let n = unsafe { GetWindowsDirectoryW(Some(&mut buf)) };
    if n == 0 || (n as usize) >= buf.len() {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..n as usize])))
}

#[cfg(windows)]
/// Resolves the System32 directory via `GetSystemDirectoryW`.
fn system_directory() -> Option<PathBuf> {
    use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buf = [0u16; 512];
    let n = unsafe { GetSystemDirectoryW(Some(&mut buf)) };
    if n == 0 || (n as usize) >= buf.len() {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..n as usize])))
}

#[cfg(windows)]
/// Appends a normalized `path` to `roots` when it is not already present.
fn push_unique_root(roots: &mut Vec<PathBuf>, path: &Path) {
    let normalized = normalize_path(path);
    if normalized.as_os_str().is_empty() {
        return;
    }
    if !roots.iter().any(|existing| existing == &normalized) {
        roots.push(normalized);
    }
}

#[cfg(windows)]
/// Canonicalizes `path` when possible and strips `\\?\` verbatim prefixes.
fn normalize_path(path: &Path) -> PathBuf {
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    strip_verbatim_prefix(canonical)
}

#[cfg(windows)]
/// Removes a leading `\\?\` extended-path prefix when present.
fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(stripped) = text.strip_prefix(r"\\?\") {
        PathBuf::from(stripped)
    } else {
        path
    }
}

/// Component-wise containment (case-insensitive on Windows).
#[cfg(windows)]
fn path_is_within(path: &Path, root: &Path) -> bool {
    let path_comps: Vec<String> = path
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase())
        .collect();
    let root_comps: Vec<String> = root
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase())
        .collect();
    if root_comps.is_empty() || path_comps.len() < root_comps.len() {
        return false;
    }
    path_comps
        .iter()
        .zip(root_comps.iter())
        .all(|(a, b)| a == b)
}

#[cfg(windows)]
/// Windows implementation of [`run_appcontainer`] with ACL grants and stdio proxying.
///
/// # Errors
///
/// Returns [`SandboxError::Backend`] when profile creation, ACL mutation, launch,
/// or guest wait fails.
fn run_appcontainer_windows(
    policy: &Policy,
    program: &Path,
    args: &[OsString],
    session: Option<&AppContainerSession>,
    handoff: Option<&crate::JailHandoff>,
) -> Result<u32, SandboxError> {
    use std::io::{self, Read, Write};
    use std::thread;
    use std::time::Duration;

    use rappct::acl::{grant_to_package, AccessMask, ResourcePath};
    use rappct::{AppContainerProfile, AppContainerSid, SecurityCapabilitiesBuilder};

    use super::windows_launch::{launch_appcontainer_guest, LaunchRequest};

    let plan = plan_appcontainer(policy);
    let owned_session;
    let session = match session {
        Some(existing) => existing,
        None => {
            owned_session = AppContainerSession::create(policy.label())?;
            &owned_session
        }
    };
    let package_sid = session.package_sid().to_string();
    let profile_name = session.profile_name().to_string();

    let profile = AppContainerProfile {
        name: profile_name.clone(),
        sid: AppContainerSid::from_sddl(&package_sid),
    };

    let mut builder = SecurityCapabilitiesBuilder::new(&profile.sid);
    if !plan.capability_names.is_empty() {
        builder = builder.with_named(&plan.capability_names);
    }
    let sec = builder.build().map_err(|err| SandboxError::Backend {
        label: policy.label().to_string(),
        backend: "appcontainer",
        detail: format!("capability SID derivation failed: {err}"),
    })?;

    // Fail closed on OS-managed write grants before mutating any DACL.
    for path in policy.resolved_writes() {
        if matches!(classify_acl_path(&path), AclPathClass::AmbientOsRuntime) {
            return Err(SandboxError::Backend {
                label: policy.label().to_string(),
                backend: "appcontainer",
                detail: format!(
                    "refusing ACL write grant under OS-managed path {}",
                    path.display()
                ),
            });
        }
    }

    // Keep grants for the life of the launch; revoke afterward (unique SID ⇒
    // REVOKE_ACCESS cannot tear down another launch’s trustee).
    let mut grants: Vec<AclGrant> = Vec::new();
    let mut allowlisted: Vec<PathBuf> = Vec::new();
    let mut granted_paths = std::collections::HashSet::new();

    // Writes first so a path in both lists is not double-granted.
    for path in policy.resolved_writes() {
        if !granted_paths.insert(path.clone()) {
            continue;
        }
        let is_dir = path.is_dir();
        let access = write_access(is_dir);
        let target = if is_dir {
            ResourcePath::Directory(path.clone())
        } else {
            ResourcePath::File(path.clone())
        };
        {
            let _lock = acl_api_lock();
            grant_to_package(target, &profile.sid, access).map_err(|err| {
                SandboxError::Backend {
                    label: policy.label().to_string(),
                    backend: "appcontainer",
                    detail: format!("ACL grant (write) {}: {err}", path.display()),
                }
            })?;
        }
        allowlisted.push(path.clone());
        grants.push(AclGrant {
            path,
            package_sid: package_sid.clone(),
            is_dir,
            propagate: is_dir,
            active: true,
        });
    }

    for path in policy.resolved_reads() {
        if !granted_paths.insert(path.clone()) {
            continue;
        }
        match classify_acl_path(&path) {
            AclPathClass::AmbientOsRuntime => {
                tracing::debug!(
                    path = %path.display(),
                    "skipping AppContainer ACL grant on ambient OS runtime path"
                );
                continue;
            }
            AclPathClass::Explicit => {}
        }
        let access = AccessMask(AccessMask::FILE_GENERIC_READ.0 | FILE_GENERIC_EXECUTE);
        let is_dir = path.is_dir();
        let target = if is_dir {
            ResourcePath::Directory(path.clone())
        } else {
            ResourcePath::File(path.clone())
        };
        {
            let _lock = acl_api_lock();
            grant_to_package(target, &profile.sid, access).map_err(|err| {
                SandboxError::Backend {
                    label: policy.label().to_string(),
                    backend: "appcontainer",
                    detail: format!("ACL grant (read) {}: {err}", path.display()),
                }
            })?;
        }
        allowlisted.push(path.clone());
        grants.push(AclGrant {
            path,
            package_sid: package_sid.clone(),
            is_dir,
            propagate: is_dir,
            active: true,
        });
    }

    // AppContainers cannot walk into a granted leaf without FILE_TRAVERSE on
    // each ancestor. Directory grants inherit onto children, so ancestors get
    // no-inheritance traverse only — never `%TEMP%` itself. The write does not
    // use `SetSecurityInfo`: that API propagates every inheritable ACE already
    // on the parent, and doing so on `%TEMP%` or a build tree holds
    // `Local\bookclerk-dacl-tx` for the whole walk.
    let mut seen_ancestors = std::collections::HashSet::new();
    for path in &allowlisted {
        for ancestor in ancestor_directories(path) {
            if !seen_ancestors.insert(ancestor.clone()) {
                continue;
            }
            if matches!(classify_acl_path(&ancestor), AclPathClass::AmbientOsRuntime) {
                continue;
            }
            match grant_directory_traverse_no_inherit(&package_sid, &ancestor) {
                Ok(()) => grants.push(AclGrant {
                    path: ancestor,
                    package_sid: package_sid.clone(),
                    is_dir: true,
                    propagate: false,
                    active: true,
                }),
                Err(err) => {
                    tracing::debug!(
                        path = %ancestor.display(),
                        error = %err,
                        "optional ancestor traverse ACL grant failed"
                    );
                }
            }
        }
    }

    // Grant the executable when it is an explicit (non-OS) path. Never ACE
    // System32 binaries — ALL APPLICATION PACKAGES covers those.
    if program.exists()
        && matches!(classify_acl_path(program), AclPathClass::Explicit)
        && granted_paths.insert(program.to_path_buf())
    {
        let access = AccessMask(AccessMask::FILE_GENERIC_READ.0 | FILE_GENERIC_EXECUTE);
        let target = ResourcePath::File(program.to_path_buf());
        let grant_result = {
            let _lock = acl_api_lock();
            grant_to_package(target, &profile.sid, access)
        };
        match grant_result {
            Ok(()) => grants.push(AclGrant {
                path: program.to_path_buf(),
                package_sid: package_sid.clone(),
                is_dir: false,
                propagate: false,
                active: true,
            }),
            Err(err) => {
                tracing::debug!(
                    path = %program.display(),
                    error = %err,
                    "optional ACL grant for guest executable failed"
                );
            }
        }
    }

    let (cwd, child_env) = appcontainer_child_context(&profile, policy)?;

    // Host-created profile / Temp dirs may lack Package SID ACEs (CreateAppContainerProfile
    // ACLs the root; create_dir_all as the host user does not). Grant write for the
    // launch lifetime so guest TEMP round-trips succeed.
    for path in [&cwd, &cwd.join("Temp")] {
        if path.exists() && granted_paths.insert(path.clone()) {
            match grant_package_access(&package_sid, path, true) {
                Ok(()) => grants.push(AclGrant {
                    path: path.clone(),
                    package_sid: package_sid.clone(),
                    is_dir: true,
                    propagate: true,
                    active: true,
                }),
                Err(err) => {
                    drop(grants);
                    return Err(SandboxError::Backend {
                        label: policy.label().to_string(),
                        backend: "appcontainer",
                        detail: format!(
                            "ACL grant for AppContainer profile path {}: {err}",
                            path.display()
                        ),
                    });
                }
            }
        }
    }

    // CreateProcess: lpApplicationName = exe, lpCommandLine must still begin with
    // argv[0] (the program image) so Rust/C argv parsing lines up.
    let cmdline = windows_command_line(program, args);
    let job_limits = job_limits_for_policy(policy);
    let (extra_handles, explicit_stdin, explicit_stdout) = handoff_handles(handoff);
    let request = LaunchRequest {
        exe: program,
        cmdline,
        cwd,
        env: child_env,
        sec: Some(&sec),
        job: job_limits,
        extra_handles,
        explicit_stdin,
        explicit_stdout,
    };

    let mut io = match launch_appcontainer_guest(request) {
        Ok(io) => io,
        Err(err) => {
            drop(grants);
            return Err(SandboxError::Backend {
                label: policy.label().to_string(),
                backend: "appcontainer",
                detail: format!("CreateProcess AppContainer failed: {err}"),
            });
        }
    };
    // Grants are done. Let a sibling jail's ACL proceed. The event is
    // session-local and is not inherited by the AppContainer child.
    signal_jail_ready();

    let mut child_stdin = io.stdin.take();
    let mut child_stdout = io.stdout.take();
    let mut child_stderr = io.stderr.take();

    // Stdin copier: after the guest exits we must not block forever on the
    // jail's still-open stdin (plugin hosts keep the write end alive). Detach
    // once wait returns so ACL revoke / profile delete can proceed.
    let t_in = thread::spawn(move || {
        if let Some(mut dest) = child_stdin.take() {
            let _ = io::copy(&mut io::stdin(), &mut dest);
            let _ = dest.flush();
        }
    });
    // Flush after every chunk: when the jail's stdout is a pipe (CI, plugin
    // host), the runtime may fully buffer; JSON-RPC lines must reach the parent
    // before the guest exits.
    let t_out = thread::spawn(move || {
        if let Some(mut src) = child_stdout.take() {
            let _ = copy_flushing(&mut src, &mut io::stdout());
        }
    });
    let stderr_budget = stderr_byte_budget_for_label(policy.label());
    let t_err = thread::spawn(move || {
        if let Some(src) = child_stderr.take() {
            let mut limited = src.take(stderr_budget);
            let _ = copy_flushing(&mut limited, &mut io::stderr());
        }
    });

    // Dropping `io` after wait closes the Job (kill-on-close) before ACL/profile
    // cleanup so descendants cannot outlive grants or DeleteAppContainerProfile.
    let wait_result = io.wait(None);
    // Drain stdout/stderr briefly, then detach. Joining forever deadlocks when
    // the parent stopped reading (full pipe) — the same lifecycle that keeps
    // stdin open after the guest exits. ACL revoke must not wait on that.
    join_proxy_timeout(t_out, Duration::from_secs(2));
    join_proxy_timeout(t_err, Duration::from_secs(2));
    drop(t_in);
    let code = match wait_result {
        Ok(code) => code,
        Err(err) => {
            drop(grants);
            return Err(SandboxError::Backend {
                label: policy.label().to_string(),
                backend: "appcontainer",
                detail: format!("waiting for AppContainer guest failed: {err}"),
            });
        }
    };
    drop(grants);

    tracing::debug!(
        label = %policy.label(),
        profile = %profile_name,
        package_sid = %package_sid,
        exit = code,
        "AppContainer guest exited"
    );
    Ok(code)
}

/// Launch without AppContainer, inheriting handoff handles and pumping stdio.
#[cfg(windows)]
fn run_unconfined_windows(
    program: &Path,
    args: &[OsString],
    handoff: &crate::JailHandoff,
) -> Result<u32, SandboxError> {
    use std::io::{self, Read, Write};
    use std::thread;
    use std::time::Duration;

    use super::windows_launch::{launch_appcontainer_guest, LaunchRequest};

    let cmdline = windows_command_line(program, args);
    let cwd = std::env::current_dir().map_err(|err| SandboxError::Backend {
        label: "unconfined".into(),
        backend: "appcontainer",
        detail: format!("current_dir: {err}"),
    })?;
    let env = appcontainer_child_env(std::env::vars_os(), &cwd, &std::env::temp_dir());
    let (extra_handles, explicit_stdin, explicit_stdout) = handoff_handles(Some(handoff));
    let request = LaunchRequest {
        exe: program,
        cmdline,
        cwd,
        env,
        sec: None,
        job: super::windows_launch::JobResourceLimits::default(),
        extra_handles,
        explicit_stdin,
        explicit_stdout,
    };
    let mut io = launch_appcontainer_guest(request).map_err(|err| SandboxError::Backend {
        label: "unconfined".into(),
        backend: "appcontainer",
        detail: format!("CreateProcess (unconfined handoff) failed: {err}"),
    })?;
    signal_jail_ready();
    let mut child_stdin = io.stdin.take();
    let mut child_stdout = io.stdout.take();
    let mut child_stderr = io.stderr.take();
    let t_in = thread::spawn(move || {
        if let Some(mut dest) = child_stdin.take() {
            let _ = io::copy(&mut io::stdin(), &mut dest);
            let _ = dest.flush();
        }
    });
    let t_out = thread::spawn(move || {
        if let Some(mut src) = child_stdout.take() {
            let _ = copy_flushing(&mut src, &mut io::stdout());
        }
    });
    let t_err = thread::spawn(move || {
        if let Some(src) = child_stderr.take() {
            let mut limited = src.take(1024 * 1024);
            let _ = copy_flushing(&mut limited, &mut io::stderr());
        }
    });
    let wait_result = io.wait(None);
    join_proxy_timeout(t_out, Duration::from_secs(2));
    join_proxy_timeout(t_err, Duration::from_secs(2));
    drop(t_in);
    wait_result.map_err(|err| SandboxError::Backend {
        label: "unconfined".into(),
        backend: "appcontainer",
        detail: format!("waiting for unconfined guest failed: {err}"),
    })
}

/// Decode [`crate::JailHandoff`] handle integers into Win32 [`HANDLE`]s.
#[cfg(windows)]
fn handoff_handles(
    handoff: Option<&crate::JailHandoff>,
) -> (
    Vec<windows::Win32::Foundation::HANDLE>,
    Option<windows::Win32::Foundation::HANDLE>,
    Option<windows::Win32::Foundation::HANDLE>,
) {
    use super::windows_launch::handle_from_u64;

    let Some(handoff) = handoff else {
        return (Vec::new(), None, None);
    };
    let extra = handoff
        .inherited_extra_handles()
        .into_iter()
        .map(handle_from_u64)
        .collect();
    (
        extra,
        handoff.stdin.map(handle_from_u64),
        handoff.stdout.map(handle_from_u64),
    )
}

/// Join a stdio proxy briefly after the guest exits; detach if it does not
/// finish (parent pipe full / unread).
#[cfg(windows)]
fn join_proxy_timeout(handle: std::thread::JoinHandle<()>, limit: std::time::Duration) {
    let start = std::time::Instant::now();
    loop {
        if handle.is_finished() {
            let _ = handle.join();
            return;
        }
        if start.elapsed() >= limit {
            drop(handle);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// Copy bytes and flush the writer after each successful read so parents that
/// poll stdout mid-flight (JSON-RPC) are not stuck behind a full
/// stdio buffer until guest EOF.
#[cfg(windows)]
fn copy_flushing<R: std::io::Read + ?Sized, W: std::io::Write + ?Sized>(
    reader: &mut R,
    writer: &mut W,
) -> std::io::Result<u64> {
    let mut buf = [0u8; 8 * 1024];
    let mut written = 0u64;
    loop {
        match reader.read(&mut buf) {
            Ok(0) => {
                writer.flush()?;
                return Ok(written);
            }
            Ok(n) => {
                writer.write_all(&buf[..n])?;
                writer.flush()?;
                written += n as u64;
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
}

/// Job resource limits: Spec fields override label heuristics.
#[cfg(windows)]
fn job_limits_for_policy(policy: &Policy) -> super::windows_launch::JobResourceLimits {
    use super::windows_launch::JobResourceLimits;
    let limits = policy.resolved_job_limits();
    JobResourceLimits {
        memory_bytes: limits
            .memory_bytes
            .map(|b| usize::try_from(b).unwrap_or(usize::MAX)),
        cpu_rate_percent: limits.cpu_rate_percent,
        active_processes: limits.active_processes,
    }
}

/// Cap proxied stderr so a noisy guest cannot pin the jail host indefinitely.
#[cfg(windows)]
fn stderr_byte_budget_for_label(label: &str) -> u64 {
    if label.to_ascii_lowercase().contains("media") {
        16 * 1024 * 1024
    } else {
        1024 * 1024
    }
}

/// Resolve AppContainer-local cwd / TEMP and a deliberate child environment.
#[cfg(windows)]
fn appcontainer_child_context(
    profile: &rappct::AppContainerProfile,
    policy: &Policy,
) -> Result<(PathBuf, Vec<(OsString, OsString)>), SandboxError> {
    let folder = resolve_appcontainer_folder(profile, policy)?;
    std::fs::create_dir_all(&folder).map_err(|err| SandboxError::Backend {
        label: policy.label().to_string(),
        backend: "appcontainer",
        detail: format!(
            "could not create AppContainer folder {}: {err}",
            folder.display()
        ),
    })?;
    let temp = folder.join("Temp");
    std::fs::create_dir_all(&temp).map_err(|err| SandboxError::Backend {
        label: policy.label().to_string(),
        backend: "appcontainer",
        detail: format!(
            "could not create AppContainer Temp {}: {err}",
            temp.display()
        ),
    })?;

    let env = appcontainer_child_env(std::env::vars_os(), &folder, &temp);
    Ok((folder, env))
}

/// Profile-local variables the AppContainer child always gets from the jail.
#[cfg(any(windows, test))]
const APPCONTAINER_PROFILE_ENV: [&str; 3] = ["LOCALAPPDATA", "TEMP", "TMP"];

/// Child environment for an AppContainer launch.
///
/// Mirrors the Unix jail, which `exec`s with its own environment: the caller
/// that spawned `bookclerk-jail` already curated it (the plugin host clears
/// the environment and sets only allowlisted and bootstrap variables such as
/// `BOOKCLERK_PLUGIN_ROOT` / `BOOKCLERK_NATIVE_BACKEND`). Only the profile
/// locations are replaced, so the guest never sees the host user's
/// `LOCALAPPDATA` / `TEMP`, and the jail spec is never forwarded.
///
/// # Arguments
///
/// * `inherited` - The jail's environment (`std::env::vars_os()`).
/// * `folder` - AppContainer profile folder (guest `LOCALAPPDATA`).
/// * `temp` - Profile `Temp` directory (guest `TEMP` / `TMP`).
#[cfg(any(windows, test))]
fn appcontainer_child_env(
    inherited: impl IntoIterator<Item = (OsString, OsString)>,
    folder: &Path,
    temp: &Path,
) -> Vec<(OsString, OsString)> {
    let replaced = |key: &OsString| {
        let key = key.to_string_lossy();
        key.eq_ignore_ascii_case(crate::SPEC_ENV)
            || key.eq_ignore_ascii_case(crate::JAIL_HANDOFF_ENV)
            || APPCONTAINER_PROFILE_ENV
                .iter()
                .any(|k| key.eq_ignore_ascii_case(k))
    };
    let mut env: Vec<(OsString, OsString)> = vec![
        (
            OsString::from("LOCALAPPDATA"),
            folder.as_os_str().to_os_string(),
        ),
        (OsString::from("TEMP"), temp.as_os_str().to_os_string()),
        (OsString::from("TMP"), temp.as_os_str().to_os_string()),
    ];
    env.extend(inherited.into_iter().filter(|(key, _)| !replaced(key)));
    env
}

/// Resolve the AppContainer profile folder via `GetAppContainerFolderPath`.
///
/// Docs describe `%LOCALAPPDATA%\Packages\<moniker>\AC`. On current Windows CI,
/// the API returns `%LOCALAPPDATA%\Packages\<package-SID>` (no `\AC` suffix).
/// The API result is authoritative when it sits under Known Folder
/// LocalAppData\Packages; Bookclerk never synthesizes a Packages path on failure.
#[cfg(windows)]
fn resolve_appcontainer_folder(
    profile: &rappct::AppContainerProfile,
    policy: &Policy,
) -> Result<PathBuf, SandboxError> {
    let packages_root = host_local_app_data().map(|base| base.join("Packages"));
    let sid = profile.sid.as_string();
    match profile.folder_path() {
        Ok(path)
            if path_is_safe_appcontainer_folder(
                &path,
                &profile.name,
                sid,
                packages_root.as_deref(),
            ) =>
        {
            // Measured: GetAppContainerFolderPath → Packages\<SID>.
            // Documented / OS env redirect → Packages\<moniker>\AC.
            // Create both (API root + moniker\AC) so host prep and guest TEMP agree.
            let api_ac = path.join("AC");
            std::fs::create_dir_all(api_ac.join("Temp")).map_err(|err| SandboxError::Backend {
                label: policy.label().to_string(),
                backend: "appcontainer",
                detail: format!(
                    "could not create AppContainer API Temp {}: {err}",
                    api_ac.join("Temp").display()
                ),
            })?;
            if let Some(root) = packages_root.as_deref() {
                let moniker_ac = root.join(&profile.name).join("AC");
                std::fs::create_dir_all(moniker_ac.join("Temp")).map_err(|err| {
                    SandboxError::Backend {
                        label: policy.label().to_string(),
                        backend: "appcontainer",
                        detail: format!(
                            "could not create AppContainer moniker Temp {}: {err}",
                            moniker_ac.join("Temp").display()
                        ),
                    }
                })?;
                // Prefer moniker\AC for cwd/LOCALAPPDATA — matches OS TEMP redirect.
                Ok(moniker_ac)
            } else {
                Ok(api_ac)
            }
        }
        Ok(path) => Err(SandboxError::Backend {
            label: policy.label().to_string(),
            backend: "appcontainer",
            detail: format!(
                "GetAppContainerFolderPath returned unsafe path {} \
                 (expected under LocalAppData\\Packages\\ for moniker {} / SID {})",
                path.display(),
                profile.name,
                sid
            ),
        }),
        Err(err) => Err(SandboxError::Backend {
            label: policy.label().to_string(),
            backend: "appcontainer",
            detail: format!(
                "GetAppContainerFolderPath failed ({err}); refusing to synthesize a profile path"
            ),
        }),
    }
}

/// Host LocalAppData via Known Folder API (not mutable environment variables).
#[cfg(windows)]
fn host_local_app_data() -> Option<PathBuf> {
    use windows::core::PWSTR;
    use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

    unsafe {
        let pwstr: PWSTR =
            SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DEFAULT, None).ok()?;
        if pwstr.is_null() {
            return None;
        }
        let path = pwstr.to_string().ok().map(PathBuf::from);
        windows::Win32::System::Com::CoTaskMemFree(Some(pwstr.0.cast()));
        path
    }
}

/// Validate GetAppContainerFolderPath under Known Folder Packages.
///
/// Accepts either the documented `Packages\<moniker>\AC` layout or the measured
/// `Packages\<package-SID>` / `Packages\<package-SID>\AC` return from the API.
#[cfg(any(test, windows))]
fn path_is_safe_appcontainer_folder(
    path: &Path,
    moniker: &str,
    package_sid: &str,
    packages_root: Option<&Path>,
) -> bool {
    let lower = path
        .to_string_lossy()
        .to_ascii_lowercase()
        .replace('/', "\\");
    let moniker_l = moniker.to_ascii_lowercase();
    let sid_l = package_sid.to_ascii_lowercase();
    if moniker_l.is_empty() && sid_l.is_empty() {
        return false;
    }
    // Reject nested Packages remapping / junction smuggling.
    if lower.matches("\\packages\\").count() != 1 {
        return false;
    }
    let moniker_ok = !moniker_l.is_empty()
        && (lower.contains(&format!("\\packages\\{moniker_l}\\ac"))
            || lower.ends_with(&format!("\\packages\\{moniker_l}"))
            || lower.ends_with(&format!("\\packages\\{moniker_l}\\ac")));
    let sid_ok = !sid_l.is_empty()
        && (lower.contains(&format!("\\packages\\{sid_l}"))
            && !lower.contains(&format!("\\packages\\{sid_l}\\packages\\")));
    if !moniker_ok && !sid_ok {
        return false;
    }
    if let Some(root) = packages_root {
        let root_l = root
            .to_string_lossy()
            .to_ascii_lowercase()
            .replace('/', "\\");
        if !lower.starts_with(&root_l) {
            return false;
        }
    }
    true
}

/// `FILE_GENERIC_EXECUTE` (not always re-exported by every windows-rs feature set).
#[cfg(windows)]
const FILE_GENERIC_EXECUTE: u32 = 0x0012_00A0;

/// Right on a folder to delete and rename what is in it.
#[cfg(windows)]
const FILE_DELETE_CHILD: u32 = 0x0000_0040;

/// Access a write grant gives: read, write and execute and, in a folder,
/// deleting and renaming the entries below it, as a write grant allows on
/// Linux and macOS.
///
/// The folder itself gets no `DELETE`, so a guest cannot remove or move away
/// the folder it was handed.
///
/// # Arguments
///
/// * `is_dir` - Whether the grant is for a folder rather than one file.
#[cfg(windows)]
fn write_access(is_dir: bool) -> rappct::acl::AccessMask {
    use rappct::acl::AccessMask;

    let access =
        AccessMask::FILE_GENERIC_READ.0 | AccessMask::FILE_GENERIC_WRITE.0 | FILE_GENERIC_EXECUTE;
    AccessMask(if is_dir {
        access | FILE_DELETE_CHILD
    } else {
        access
    })
}

/// Record one profile or DACL stage.
///
/// The line is a tracing event and a byte-capped ring entry. Raw stderr is
/// diagnostic mode, or this process's captured jail pipe. See
/// [`crate::record_spawn_diagnostic`].
#[cfg(windows)]
fn emit_spawn_line(message: &str) {
    crate::record_spawn_diagnostic(message);
}

/// Startup lines recorded by AppContainer profile, DACL, and proxy stages.
///
/// Byte-capped. Raw copies are not written to the daemon log unless
/// `BOOKCLERK_SPAWN_DIAG` is set. A jailed child's own copy stays on its
/// stderr pipe so the host forwarder can re-emit it as tracing.
#[must_use]
pub fn recent_platform_spawn_diagnostics() -> String {
    crate::snapshot_spawn_diagnostics()
}

/// Cross-process + in-process serialization for Win32 DACL mutations.
///
/// Concurrent `SetNamedSecurityInfo` / `SetEntriesInAcl` on the same path (e.g.
/// a shared media output directory used by overlapping jobs) races and surfaces
/// as `ERROR_ACCESS_DENIED`. Unique Package SIDs do not remove that race.
/// A process-local `Mutex` alone is insufficient: each `bookclerk-jail` child
/// (and separate CLI/daemon instances) can race on the same directory. The
/// named mutex `Local\bookclerk-dacl-tx` (session-local namespace) covers every
/// complete DACL read/modify/write; acquisition uses a 120s timeout and fails
/// closed with an actionable error.
#[cfg(windows)]
fn acl_api_lock() -> AclApiLock {
    match AclApiLock::acquire() {
        Ok(guard) => guard,
        Err(err) => panic!("ACL named mutex required for DACL mutation: {err}"),
    }
}

#[cfg(windows)]
/// Holds process-local and session named mutexes during DACL mutation.
pub struct AclApiLock {
    /// In-process mutex preventing concurrent DACL helpers in one process.
    _local: std::sync::MutexGuard<'static, ()>,
    /// Session `Local\bookclerk-dacl-tx` mutex handle.
    named: windows::Win32::Foundation::HANDLE,
}

#[cfg(windows)]
impl AclApiLock {
    /// Acquires both mutexes or fails closed after a 120-second timeout.
    ///
    /// # Errors
    ///
    /// Returns [`SandboxError::Backend`] when mutex creation or wait fails.
    ///
    /// # Panics
    ///
    /// Panics if the in-process mutex lock cannot be acquired (poisoned mutex).
    fn acquire() -> Result<Self, SandboxError> {
        use std::sync::Mutex;

        use windows::core::PCWSTR;
        use windows::Win32::Foundation::{
            CloseHandle, WAIT_ABANDONED_0, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
        };
        use windows::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};

        static LOCK: Mutex<()> = Mutex::new(());
        let local = LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let name: Vec<u16> = "Local\\bookclerk-dacl-tx"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        // `Local\` is per-session. Default DACL from the creating user denies
        // other users; we do not grant World/Everyone access.
        let mutex = unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr())) }.map_err(|err| {
            SandboxError::Backend {
                label: "appcontainer".into(),
                backend: "appcontainer",
                detail: format!("CreateMutexW(Local\\bookclerk-dacl-tx) failed: {err}"),
            }
        })?;

        // Per acquisition, and still fail-closed. Four concurrent jail launches
        // queue here; the host's jail-ready deadline is longer than this wait.
        const ACL_MUTEX_TIMEOUT_MS: u32 = 120_000;
        let started = std::time::Instant::now();
        let immediate = unsafe { WaitForSingleObject(mutex, 0) };
        let wait = if immediate == WAIT_TIMEOUT {
            emit_spawn_line("bookclerk-spawn: dacl mutex wait begin");
            let wait = unsafe { WaitForSingleObject(mutex, ACL_MUTEX_TIMEOUT_MS) };
            emit_spawn_line(&format!(
                "bookclerk-spawn: dacl mutex wait end elapsed_ms={}",
                started.elapsed().as_millis()
            ));
            wait
        } else {
            immediate
        };
        if wait == WAIT_FAILED {
            let _ = unsafe { CloseHandle(mutex) };
            return Err(SandboxError::Backend {
                label: "appcontainer".into(),
                backend: "appcontainer",
                detail: "WaitForSingleObject(Local\\bookclerk-dacl-tx) failed".into(),
            });
        }
        if wait == WAIT_TIMEOUT {
            let _ = unsafe { CloseHandle(mutex) };
            return Err(SandboxError::Backend {
                label: "appcontainer".into(),
                backend: "appcontainer",
                detail: format!(
                    "timed out after {}s waiting for Local\\bookclerk-dacl-tx \
                     (another Bookclerk process is mutating DACLs)",
                    ACL_MUTEX_TIMEOUT_MS / 1000
                ),
            });
        }
        if wait != WAIT_OBJECT_0 && wait != WAIT_ABANDONED_0 {
            let _ = unsafe { CloseHandle(mutex) };
            return Err(SandboxError::Backend {
                label: "appcontainer".into(),
                backend: "appcontainer",
                detail: format!("unexpected wait result for ACL mutex: {wait:?}"),
            });
        }

        Ok(Self {
            _local: local,
            named: mutex,
        })
    }
}

#[cfg(windows)]
impl Drop for AclApiLock {
    fn drop(&mut self) {
        unsafe {
            use windows::Win32::Foundation::{CloseHandle, HANDLE};
            use windows::Win32::System::Threading::ReleaseMutex;
            let _ = ReleaseMutex(self.named);
            let _ = CloseHandle(self.named);
            self.named = HANDLE::default();
        }
    }
}

/// Session-local event signaled after this process `CreateProcess`es its child.
///
/// The plugin host creates one named `Local\bookclerk-jail-ready-<pid>` event
/// before it writes the jail handoff, then waits until this process signals
/// it after `CreateProcess`. That sequences sibling `bookclerk-jail` processes
/// so their DACL grants do not overlap for the whole 120s
/// `Local\bookclerk-dacl-tx` timeout.
/// The event is not placed on the AppContainer handle list and its default
/// DACL does not grant the Package SID.
#[cfg(windows)]
pub struct JailReady {
    /// Manual-reset event handle stored as an integer so the value is `Send`.
    handle: isize,
}

#[cfg(windows)]
impl JailReady {
    /// Create an unsignaled manual-reset event named for `pid`.
    ///
    /// # Errors
    ///
    /// Returns an I/O error when `CreateEventW` fails.
    pub fn create(pid: u32) -> std::io::Result<Self> {
        use windows::core::PCWSTR;
        use windows::Win32::System::Threading::CreateEventW;

        let name = jail_ready_name(pid);
        let event = unsafe { CreateEventW(None, true, false, PCWSTR(name.as_ptr())) }
            .map_err(std::io::Error::other)?;
        Ok(Self {
            handle: event.0 as isize,
        })
    }

    /// `true` when the jail has signaled the event.
    ///
    /// # Errors
    ///
    /// Returns an I/O error when `WaitForSingleObject` fails.
    pub fn is_signaled(&self) -> std::io::Result<bool> {
        use windows::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
        use windows::Win32::System::Threading::WaitForSingleObject;

        let wait = unsafe { WaitForSingleObject(self.as_handle(), 0) };
        if wait == WAIT_OBJECT_0 {
            Ok(true)
        } else if wait == WAIT_TIMEOUT {
            Ok(false)
        } else {
            Err(std::io::Error::other(format!(
                "WaitForSingleObject(jail ready) returned {wait:?}"
            )))
        }
    }

    /// Raw event handle for `WaitForSingleObject`.
    fn as_handle(&self) -> windows::Win32::Foundation::HANDLE {
        windows::Win32::Foundation::HANDLE(self.handle as *mut std::ffi::c_void)
    }
}

#[cfg(windows)]
impl Drop for JailReady {
    fn drop(&mut self) {
        if self.handle != 0 {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(self.as_handle());
            }
            self.handle = 0;
        }
    }
}

/// NUL-terminated `Local\bookclerk-jail-ready-<pid>` name.
#[cfg(windows)]
fn jail_ready_name(pid: u32) -> Vec<u16> {
    format!("Local\\bookclerk-jail-ready-{pid}")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect()
}

/// Signal [`JailReady`] for this process when the host created one.
///
/// Missing event is success: jail tests and media launches have no waiter.
#[cfg(windows)]
fn signal_jail_ready() {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        GetCurrentProcessId, OpenEventW, SetEvent, EVENT_MODIFY_STATE, SYNCHRONIZATION_SYNCHRONIZE,
    };

    let name = jail_ready_name(unsafe { GetCurrentProcessId() });
    let Ok(event) = (unsafe {
        OpenEventW(
            EVENT_MODIFY_STATE | SYNCHRONIZATION_SYNCHRONIZE,
            false,
            PCWSTR(name.as_ptr()),
        )
    }) else {
        return;
    };
    let _ = unsafe { SetEvent(event) };
    let _ = unsafe { CloseHandle(event) };
}

/// Build CreateProcess `lpCommandLine` including argv[0].
///
/// The argument immediately after `cmd`'s `/C` or `/K` is joined **raw**: wrapping
/// a multi-word script in quotes triggers cmd's quote rule and breaks `&&`
/// chains. Embedded paths inside that script must already be quoted by the caller.
#[cfg(windows)]
fn windows_command_line(program: &Path, args: &[OsString]) -> String {
    let mut line = quote_windows_arg(program.as_os_str());
    for (i, arg) in args.iter().enumerate() {
        line.push(' ');
        let prev_is_cmd_script = i > 0
            && matches!(
                args[i - 1].to_string_lossy().as_ref(),
                "/C" | "/c" | "/K" | "/k"
            );
        if prev_is_cmd_script {
            line.push_str(&arg.to_string_lossy());
        } else {
            line.push_str(&quote_windows_arg(arg));
        }
    }
    line
}

/// Parent directories of `path` up to (but not including) the filesystem root.
fn ancestor_directories(path: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut cur = path;
    while let Some(parent) = cur.parent() {
        if parent.as_os_str().is_empty() || parent == Path::new("/") {
            break;
        }
        let text = parent.to_string_lossy();
        let trimmed = text.trim_end_matches(['\\', '/']);
        if trimmed.len() == 2 && trimmed.as_bytes().get(1) == Some(&b':') {
            break;
        }
        out.push(parent.to_path_buf());
        cur = parent;
    }
    out
}

/// Open a path for DACL RMW without following reparse points (junction-safe).
#[cfg(windows)]
fn open_path_for_dacl(path: &Path) -> Result<windows::Win32::Foundation::HANDLE, SandboxError> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, READ_CONTROL, WRITE_DAC,
    };

    let path_w: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let handle = unsafe {
        CreateFileW(
            PCWSTR(path_w.as_ptr()),
            READ_CONTROL.0 | WRITE_DAC.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )
    }
    .map_err(|err| SandboxError::Backend {
        label: "appcontainer".into(),
        backend: "appcontainer",
        detail: format!(
            "CreateFileW(reparse-safe) for {} failed: {err}",
            path.display()
        ),
    })?;
    if handle.is_invalid() {
        return Err(SandboxError::Backend {
            label: "appcontainer".into(),
            backend: "appcontainer",
            detail: format!("CreateFileW returned invalid handle for {}", path.display()),
        });
    }
    Ok(handle)
}

/// Write `dacl` onto `handle` without propagating inheritable ACEs to children.
///
/// `SetSecurityInfo` walks existing children whenever the DACL contains
/// inheritable ACEs. Ancestor traverse grants sit on broad directories and
/// must not hold the DACL mutex for that walk. `SetKernelObjectSecurity`
/// updates this object only.
///
/// # Errors
///
/// Returns the Win32 error from security-descriptor setup or the write.
#[cfg(windows)]
fn set_dacl_no_propagate(
    handle: windows::Win32::Foundation::HANDLE,
    dacl: *const windows::Win32::Security::ACL,
) -> Result<(), windows::core::Error> {
    use std::ptr;

    use windows::Win32::Security::{
        InitializeSecurityDescriptor, SetKernelObjectSecurity, SetSecurityDescriptorDacl,
        DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, SECURITY_DESCRIPTOR,
    };

    // `SECURITY_DESCRIPTOR_REVISION` from `winnt.h`.
    const SECURITY_DESCRIPTOR_REVISION: u32 = 1;
    let mut descriptor = SECURITY_DESCRIPTOR::default();
    unsafe {
        let psd = PSECURITY_DESCRIPTOR(ptr::addr_of_mut!(descriptor).cast());
        InitializeSecurityDescriptor(psd, SECURITY_DESCRIPTOR_REVISION)?;
        SetSecurityDescriptorDacl(psd, true, Some(dacl), false)?;
        SetKernelObjectSecurity(handle, DACL_SECURITY_INFORMATION, psd)
    }
}

/// Grant traverse/list on a directory with **no** inheritance.
#[cfg(windows)]
fn grant_directory_traverse_no_inherit(package_sid: &str, path: &Path) -> Result<(), SandboxError> {
    use std::ptr;

    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, LocalFree, HLOCAL};
    use windows::Win32::Security::Authorization::{
        ConvertStringSidToSidW, GetSecurityInfo, SetEntriesInAclW, EXPLICIT_ACCESS_W, GRANT_ACCESS,
        SE_FILE_OBJECT, TRUSTEE_IS_SID, TRUSTEE_IS_WELL_KNOWN_GROUP, TRUSTEE_W,
    };
    use windows::Win32::Security::{ACE_FLAGS, ACL, DACL_SECURITY_INFORMATION, PSID};
    use windows::Win32::Storage::FileSystem::FILE_GENERIC_READ;

    if matches!(classify_acl_path(path), AclPathClass::AmbientOsRuntime) {
        return Err(SandboxError::Backend {
            label: "appcontainer".into(),
            backend: "appcontainer",
            detail: format!(
                "refusing traverse ACL grant under OS-managed path {}",
                path.display()
            ),
        });
    }

    let _lock = acl_api_lock();
    let sid_w: Vec<u16> = package_sid
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let handle = open_path_for_dacl(path)?;

    unsafe {
        let mut psid = PSID(ptr::null_mut());
        if let Err(err) = ConvertStringSidToSidW(PCWSTR(sid_w.as_ptr()), &mut psid) {
            let _ = CloseHandle(handle);
            return Err(SandboxError::Backend {
                label: "appcontainer".into(),
                backend: "appcontainer",
                detail: format!("ConvertStringSidToSidW failed: {err}"),
            });
        }

        let mut trustee: TRUSTEE_W = std::mem::zeroed();
        trustee.TrusteeForm = TRUSTEE_IS_SID;
        trustee.TrusteeType = TRUSTEE_IS_WELL_KNOWN_GROUP;
        trustee.ptstrName = PWSTR(psid.0.cast());

        let mut ea: EXPLICIT_ACCESS_W = std::mem::zeroed();
        ea.grfAccessPermissions = FILE_GENERIC_READ.0 | FILE_GENERIC_EXECUTE;
        ea.grfAccessMode = GRANT_ACCESS;
        ea.grfInheritance = ACE_FLAGS(0); // this directory only
        ea.Trustee = trustee;

        let mut p_sd = windows::Win32::Security::PSECURITY_DESCRIPTOR(ptr::null_mut());
        let mut p_dacl: *mut ACL = ptr::null_mut();
        let st = GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(&mut p_dacl),
            None,
            Some(&mut p_sd),
        );
        if st.0 != 0 {
            let _ = LocalFree(Some(HLOCAL(psid.0)));
            let _ = CloseHandle(handle);
            return Err(SandboxError::Backend {
                label: "appcontainer".into(),
                backend: "appcontainer",
                detail: format!("GetSecurityInfo({}) failed: {st:?}", path.display()),
            });
        }

        let mut new_dacl: *mut ACL = ptr::null_mut();
        let st2 = SetEntriesInAclW(Some(&[ea]), Some(p_dacl as *const ACL), &mut new_dacl);
        if st2.0 != 0 {
            let _ = LocalFree(Some(HLOCAL(p_sd.0)));
            let _ = LocalFree(Some(HLOCAL(psid.0)));
            let _ = CloseHandle(handle);
            return Err(SandboxError::Backend {
                label: "appcontainer".into(),
                backend: "appcontainer",
                detail: format!("SetEntriesInAclW({}) failed: {st2:?}", path.display()),
            });
        }

        let wrote = set_dacl_no_propagate(handle, new_dacl);
        let _ = LocalFree(Some(HLOCAL(new_dacl.cast())));
        let _ = LocalFree(Some(HLOCAL(p_sd.0)));
        let _ = LocalFree(Some(HLOCAL(psid.0)));
        let _ = CloseHandle(handle);
        if let Err(err) = wrote {
            return Err(SandboxError::Backend {
                label: "appcontainer".into(),
                backend: "appcontainer",
                detail: format!(
                    "SetKernelObjectSecurity(traverse {}) failed: {err}",
                    path.display()
                ),
            });
        }
    }
    Ok(())
}

#[cfg(windows)]
/// Quotes `arg` for CreateProcess command-line parsing rules.
fn quote_windows_arg(arg: &std::ffi::OsStr) -> String {
    let s = arg.to_string_lossy();
    if s.is_empty() {
        return "\"\"".to_string();
    }
    let needs_quotes = s.chars().any(|c| c == ' ' || c == '\t' || c == '"');
    if !needs_quotes {
        return s.into_owned();
    }
    let mut out = String::from("\"");
    let mut backslashes = 0u32;
    for ch in s.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                for _ in 0..(backslashes * 2 + 1) {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            }
            _ => {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                backslashes = 0;
                out.push(ch);
            }
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

#[cfg(windows)]
/// Grants read or read/write+execute DACL access to `package_sid` on `path`.
///
/// # Errors
///
/// Returns [`SandboxError::Backend`] when the path is OS-managed or rappct refuses the grant.
fn grant_package_access(package_sid: &str, path: &Path, write: bool) -> Result<(), SandboxError> {
    use rappct::acl::{grant_to_package, AccessMask, ResourcePath};
    use rappct::AppContainerSid;

    match classify_acl_path(path) {
        AclPathClass::AmbientOsRuntime if write => {
            return Err(SandboxError::Backend {
                label: "appcontainer".to_string(),
                backend: "appcontainer",
                detail: format!(
                    "refusing ACL write grant under OS-managed path {}",
                    path.display()
                ),
            });
        }
        AclPathClass::AmbientOsRuntime => {
            return Err(SandboxError::Backend {
                label: "appcontainer".to_string(),
                backend: "appcontainer",
                detail: format!(
                    "internal error: ACL mutation requested for ambient OS path {}",
                    path.display()
                ),
            });
        }
        AclPathClass::Explicit => {}
    }

    let sid = AppContainerSid::from_sddl(package_sid);
    let access = if write {
        write_access(path.is_dir())
    } else {
        AccessMask(AccessMask::FILE_GENERIC_READ.0 | FILE_GENERIC_EXECUTE)
    };
    let target = if path.is_dir() {
        ResourcePath::Directory(path.to_path_buf())
    } else {
        ResourcePath::File(path.to_path_buf())
    };
    let _lock = acl_api_lock();
    grant_to_package(target, &sid, access).map_err(|err| SandboxError::Backend {
        label: "appcontainer".to_string(),
        backend: "appcontainer",
        detail: format!("ACL grant {}: {err}", path.display()),
    })
}

#[cfg(windows)]
/// Revokes matching Package SID ACEs from the DACL on `path`.
///
/// When `propagate` is false the new DACL is written with
/// `SetKernelObjectSecurity` so inheritable ACEs already on a directory are
/// not pushed to its children. Inheritable directory grants pass `true` and
/// still use `SetSecurityInfo`.
///
/// # Errors
///
/// Returns [`SandboxError::Backend`] when Win32 DACL APIs fail.
fn revoke_package_access(
    path: &Path,
    package_sid: &str,
    is_dir: bool,
    propagate: bool,
) -> Result<(), SandboxError> {
    if !path.exists() {
        return Ok(());
    }
    use std::ptr;

    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, LocalFree, HLOCAL};
    use windows::Win32::Security::Authorization::{
        ConvertStringSidToSidW, GetSecurityInfo, SetEntriesInAclW, SetSecurityInfo,
        EXPLICIT_ACCESS_W, REVOKE_ACCESS, SE_FILE_OBJECT, TRUSTEE_IS_SID,
        TRUSTEE_IS_WELL_KNOWN_GROUP, TRUSTEE_W,
    };
    use windows::Win32::Security::{ACE_FLAGS, ACL, DACL_SECURITY_INFORMATION, PSID};

    let _lock = acl_api_lock();
    let sid_wide: Vec<u16> = package_sid
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let handle = open_path_for_dacl(path)?;
    let mut psid = PSID(ptr::null_mut());
    unsafe {
        if let Err(err) = ConvertStringSidToSidW(PCWSTR(sid_wide.as_ptr()), &mut psid) {
            let _ = CloseHandle(handle);
            return Err(SandboxError::Backend {
                label: "appcontainer".to_string(),
                backend: "appcontainer",
                detail: format!("ConvertStringSidToSidW failed: {err}"),
            });
        }

        let mut p_sd = windows::Win32::Security::PSECURITY_DESCRIPTOR(ptr::null_mut());
        let mut p_dacl: *mut ACL = ptr::null_mut();
        let st = GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(&mut p_dacl),
            None,
            Some(&mut p_sd),
        );
        if st.0 != 0 {
            let _ = LocalFree(Some(HLOCAL(psid.0)));
            let _ = CloseHandle(handle);
            return Err(SandboxError::Backend {
                label: "appcontainer".to_string(),
                backend: "appcontainer",
                detail: format!("GetSecurityInfo(REVOKE) failed: {st:?}"),
            });
        }

        let mut trustee: TRUSTEE_W = std::mem::zeroed();
        trustee.TrusteeForm =
            windows::Win32::Security::Authorization::TRUSTEE_FORM(TRUSTEE_IS_SID.0);
        trustee.TrusteeType =
            windows::Win32::Security::Authorization::TRUSTEE_TYPE(TRUSTEE_IS_WELL_KNOWN_GROUP.0);
        trustee.ptstrName = PWSTR(psid.0 as *mut u16);

        let mut ea: EXPLICIT_ACCESS_W = std::mem::zeroed();
        ea.grfAccessPermissions = 0x001F_01FF; // GENERIC_ALL — revoke matching trustee
        ea.grfAccessMode = REVOKE_ACCESS;
        ea.grfInheritance = if is_dir {
            ACE_FLAGS(0x3) // SUB_CONTAINERS_AND_OBJECTS_INHERIT
        } else {
            ACE_FLAGS(0)
        };
        ea.Trustee = trustee;

        let mut new_dacl: *mut ACL = ptr::null_mut();
        let entries = [ea];
        let st2 = SetEntriesInAclW(Some(&entries), Some(p_dacl as *const ACL), &mut new_dacl);
        if st2.0 != 0 {
            let _ = LocalFree(Some(HLOCAL(p_sd.0)));
            let _ = LocalFree(Some(HLOCAL(psid.0)));
            let _ = CloseHandle(handle);
            return Err(SandboxError::Backend {
                label: "appcontainer".to_string(),
                backend: "appcontainer",
                detail: format!("SetEntriesInAclW(REVOKE) failed: {st2:?}"),
            });
        }

        // Traverse ACEs are not inheritable. Rewriting them with SetSecurityInfo
        // still propagates every other inheritable ACE on a broad parent.
        let wrote = if is_dir && !propagate {
            set_dacl_no_propagate(handle, new_dacl).map_err(|err| {
                format!(
                    "SetKernelObjectSecurity(REVOKE {}) failed: {err}",
                    path.display()
                )
            })
        } else {
            let st3 = SetSecurityInfo(
                handle,
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(new_dacl as *const ACL),
                None,
            );
            if st3.0 != 0 {
                Err(format!(
                    "SetSecurityInfo(REVOKE {}) failed: {st3:?}",
                    path.display()
                ))
            } else {
                Ok(())
            }
        };
        let _ = LocalFree(Some(HLOCAL(new_dacl.cast())));
        let _ = LocalFree(Some(HLOCAL(p_sd.0)));
        let _ = LocalFree(Some(HLOCAL(psid.0)));
        let _ = CloseHandle(handle);
        if let Err(detail) = wrote {
            return Err(SandboxError::Backend {
                label: "appcontainer".to_string(),
                backend: "appcontainer",
                detail,
            });
        }
    }
    Ok(())
}

/// DACL SDDL for `path`, used to prove a traverse grant did not rewrite children.
///
/// # Errors
///
/// Returns [`SandboxError::Backend`] when the security descriptor cannot be read.
#[cfg(windows)]
fn dacl_sddl(path: &Path) -> Result<String, SandboxError> {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW, GetNamedSecurityInfoW,
        SDDL_REVISION_1, SE_FILE_OBJECT,
    };
    use windows::Win32::Security::{ACL, DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR};

    let path_w: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let mut p_sd = PSECURITY_DESCRIPTOR(ptr::null_mut());
        let mut p_dacl: *mut ACL = ptr::null_mut();
        let st = GetNamedSecurityInfoW(
            PCWSTR(path_w.as_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(&mut p_dacl),
            None,
            &mut p_sd,
        );
        if st.0 != 0 {
            return Err(SandboxError::Backend {
                label: "appcontainer".into(),
                backend: "appcontainer",
                detail: format!("GetNamedSecurityInfoW failed: {st:?}"),
            });
        }
        let mut sddl = PWSTR::null();
        let mut sddl_len = 0u32;
        let ok = ConvertSecurityDescriptorToStringSecurityDescriptorW(
            p_sd,
            SDDL_REVISION_1,
            DACL_SECURITY_INFORMATION,
            &mut sddl,
            Some(&mut sddl_len),
        );
        let _ = LocalFree(Some(HLOCAL(p_sd.0)));
        if ok.is_err() || sddl.0.is_null() {
            return Err(SandboxError::Backend {
                label: "appcontainer".into(),
                backend: "appcontainer",
                detail: "ConvertSecurityDescriptorToStringSecurityDescriptorW failed".into(),
            });
        }
        // Length is in characters and includes the trailing NUL.
        let len = sddl_len.saturating_sub(1) as usize;
        let slice = std::slice::from_raw_parts(sddl.0, len);
        let text = String::from_utf16_lossy(slice);
        let _ = LocalFree(Some(HLOCAL(sddl.0.cast())));
        Ok(text)
    }
}

/// Return whether `package_sid` still appears in the DACL SDDL for `path`.
///
/// Used by integration tests to prove temporary ACEs are cleaned up.
///
/// # Errors
///
/// Returns [`SandboxError::Backend`] when the security descriptor cannot be read.
#[cfg(windows)]
pub fn dacl_mentions_sid(path: &Path, package_sid: &str) -> Result<bool, SandboxError> {
    let text = dacl_sddl(path)?;
    Ok(text
        .to_ascii_lowercase()
        .contains(&package_sid.to_ascii_lowercase()))
}

#[cfg(windows)]
use std::os::windows::ffi::OsStrExt;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Policy;

    /// One journal row. Paths need not exist; missing paths count as revoked.
    fn journal_entry(path: &str, sid: &str) -> AclJournalEntry {
        AclJournalEntry {
            path: PathBuf::from(path),
            package_sid: sid.to_string(),
            is_dir: true,
            propagate: false,
        }
    }

    #[test]
    fn revoke_keeps_only_the_failing_entry_and_continues() {
        set_test_fail_acl_revoke(Some(1));
        let mut entries = vec![
            journal_entry("/bookclerk-acl-test/first", "S-1-15-2-111"),
            journal_entry("/bookclerk-acl-test/middle", "S-1-15-2-222"),
            journal_entry("/bookclerk-acl-test/last", "S-1-15-2-333"),
        ];
        let err = revoke_acl_journal_retain(&mut entries).expect_err("middle entry fails");
        assert!(err.to_string().contains("test ACL revoke failure"));
        assert_eq!(entries.len(), 1, "later entries are still revoked");
        assert_eq!(entries[0].package_sid, "S-1-15-2-222");
        set_test_fail_acl_revoke(None);
        revoke_acl_journal_retain(&mut entries).expect("retry clears the kept entry");
        assert!(entries.is_empty());
    }

    #[test]
    fn appcontainer_child_env_keeps_curated_env_and_replaces_profile_paths() {
        let inherited = [
            ("BOOKCLERK_PLUGIN_ROOT", "C:\\plugins\\probe"),
            ("BOOKCLERK_NATIVE_BACKEND", "C:\\plugins\\probe\\probe.exe"),
            ("SystemRoot", "C:\\Windows"),
            ("LocalAppData", "C:\\Users\\host\\AppData\\Local"),
            ("TEMP", "C:\\Users\\host\\Temp"),
            ("tmp", "C:\\Users\\host\\Temp"),
            (crate::SPEC_ENV, "{\"label\":\"x\"}"),
            (crate::JAIL_HANDOFF_ENV, "1"),
        ]
        .map(|(k, v)| (OsString::from(k), OsString::from(v)));
        let folder = Path::new("C:\\Users\\host\\AppData\\Local\\Packages\\bc.x\\AC");
        let temp = folder.join("Temp");
        let env = appcontainer_child_env(inherited, folder, &temp);
        let get = |key: &str| {
            let hits: Vec<_> = env
                .iter()
                .filter(|(k, _)| k.to_string_lossy().eq_ignore_ascii_case(key))
                .map(|(_, v)| v.clone())
                .collect();
            assert!(hits.len() <= 1, "{key} set {} times", hits.len());
            hits.into_iter().next()
        };
        assert_eq!(get("LOCALAPPDATA"), Some(folder.as_os_str().to_os_string()));
        assert_eq!(get("TEMP"), Some(temp.as_os_str().to_os_string()));
        assert_eq!(get("TMP"), Some(temp.as_os_str().to_os_string()));
        assert_eq!(
            get("BOOKCLERK_PLUGIN_ROOT"),
            Some(OsString::from("C:\\plugins\\probe"))
        );
        assert!(get("BOOKCLERK_NATIVE_BACKEND").is_some());
        assert!(get("SystemRoot").is_some());
        assert_eq!(
            get(crate::SPEC_ENV),
            None,
            "the jail spec must not reach the guest"
        );
        assert_eq!(
            get(crate::JAIL_HANDOFF_ENV),
            None,
            "the jail handoff flag must not reach the guest"
        );
    }

    #[test]
    fn deny_maps_to_no_network_caps() {
        let plan = plan_appcontainer(&Policy::new("t").net(NetPolicy::Deny));
        assert!(plan.capability_names.is_empty());
        assert_eq!(plan.label_stem, "t");
    }

    #[test]
    fn outbound_maps_to_internet_client() {
        let plan = plan_appcontainer(&Policy::new("t").net(NetPolicy::Outbound));
        assert_eq!(plan.capability_names, ["internetClient"]);
    }

    #[test]
    fn local_ipc_maps_to_no_network_caps() {
        let plan = plan_appcontainer(&Policy::new("t").net(NetPolicy::LocalIpc));
        assert!(plan.capability_names.is_empty());
    }

    #[test]
    fn plan_is_pure_and_does_not_require_windows() {
        // Must succeed on every host — no CreateAppContainerProfile.
        let plan = plan_appcontainer(&Policy::new("plugin:libro"));
        assert_eq!(plan.label_stem, "plugin.libro");
    }

    #[test]
    fn profile_stem_sanitizes_plugin_labels() {
        assert_eq!(profile_name_for_label("plugin:libro"), "plugin.libro");
        assert_eq!(profile_name_for_label("!!!"), "guest");
    }

    #[test]
    fn unique_monikers_differ_for_the_same_label() {
        let a = unique_profile_moniker("media-worker:fixup");
        let b = unique_profile_moniker("media-worker:fixup");
        assert_ne!(a, b);
        assert!(a.len() <= 64, "{a}");
        assert!(b.len() <= 64, "{b}");
        assert!(a.starts_with("bc."));
    }

    #[test]
    fn long_labels_that_share_a_64_char_prefix_still_get_distinct_monikers() {
        let shared = "y".repeat(80);
        let a = unique_profile_moniker(&format!("{shared}-one"));
        let b = unique_profile_moniker(&format!("{shared}-two"));
        assert_ne!(a, b);
        assert!(a.len() <= 64);
        assert!(b.len() <= 64);
    }

    #[test]
    fn appcontainer_folder_validation_accepts_measured_and_doc_layouts() {
        let packages = std::path::PathBuf::from(r"C:\Users\me\AppData\Local\Packages");
        let sid = "S-1-15-2-1-2-3-4-5-6-7";
        let moniker_ac = packages.join("bc.example").join("AC");
        assert!(path_is_safe_appcontainer_folder(
            &moniker_ac,
            "bc.example",
            sid,
            Some(packages.as_path())
        ));
        let sid_path = packages.join(sid);
        assert!(path_is_safe_appcontainer_folder(
            &sid_path,
            "bc.example",
            sid,
            Some(packages.as_path())
        ));
        let wrong_sid = packages.join("S-1-15-2-9-9-9-9-9-9-9");
        assert!(!path_is_safe_appcontainer_folder(
            &wrong_sid,
            "bc.example",
            sid,
            Some(packages.as_path())
        ));
        let nested = packages.join("evil").join("Packages").join(sid);
        assert!(!path_is_safe_appcontainer_folder(
            &nested,
            "bc.example",
            sid,
            Some(packages.as_path())
        ));
        let outside = std::path::PathBuf::from(r"C:\Temp\Packages").join(sid);
        assert!(!path_is_safe_appcontainer_folder(
            &outside,
            "bc.example",
            sid,
            Some(packages.as_path())
        ));
    }

    #[cfg(windows)]
    #[test]
    fn jail_ready_event_starts_clear_and_signals() {
        let ready = JailReady::create(std::process::id()).expect("create");
        assert!(!ready.is_signaled().expect("poll"));
        signal_jail_ready();
        assert!(ready.is_signaled().expect("signaled"));
    }

    /// Ancestor traverse must add `FILE_TRAVERSE` on the directory itself and
    /// leave children untouched. `SetSecurityInfo` would rewrite every child
    /// while holding the session DACL mutex.
    #[cfg(windows)]
    #[test]
    fn traverse_grant_does_not_rewrite_child_dacl() {
        let dir = tempfile::tempdir().expect("tempdir");
        let parent = dir.path().join("parent");
        std::fs::create_dir(&parent).expect("parent");
        let child = parent.join("child.txt");
        std::fs::write(&child, b"x").expect("child");
        let before = dacl_sddl(&child).expect("child dacl before");

        let session = AppContainerSession::create("traverse-no-propagate").expect("profile");
        grant_directory_traverse_no_inherit(session.package_sid(), &parent)
            .expect("traverse grant");
        let during = dacl_sddl(&child).expect("child dacl during");
        assert_eq!(before, during, "traverse grant rewrote the child DACL");
        assert!(
            dacl_mentions_sid(&parent, session.package_sid()).expect("parent dacl"),
            "parent is missing the traverse ACE"
        );

        revoke_package_access(&parent, session.package_sid(), true, false).expect("revoke");
        assert!(
            !dacl_mentions_sid(&parent, session.package_sid()).expect("parent dacl after revoke"),
            "traverse ACE survived revoke"
        );
        let after = dacl_sddl(&child).expect("child dacl after");
        assert_eq!(before, after, "revoke rewrote the child DACL");
    }

    #[test]
    fn journal_lists_leaves_ancestors_and_profile_dirs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let leaf = dir.path().join("install");
        std::fs::create_dir(&leaf).expect("leaf");
        let nested = leaf.join("guest");
        std::fs::create_dir(&nested).expect("nested");
        let program = nested.join("guest.bin");
        std::fs::write(&program, b"x").expect("program");
        let profile = dir.path().join("profile");
        let mut spec = crate::Spec::new("journal");
        spec.writes.push(leaf.clone());
        spec.reads.push(nested.clone());
        let entries = plan_acl_journal(
            &spec,
            "S-1-15-2-test",
            Some(&program),
            std::slice::from_ref(&profile),
        );
        let find = |path: &Path, propagate: bool| {
            entries
                .iter()
                .find(|entry| entry.path == path && entry.propagate == propagate)
        };
        let write = find(&leaf, true).expect("write leaf");
        assert!(write.is_dir);
        assert_eq!(write.package_sid, "S-1-15-2-test");
        assert!(find(&nested, true).is_some(), "read directory");
        assert!(find(&program, false).is_some(), "executable");
        let profile_entry = find(&profile, true).expect("profile dir");
        assert!(profile_entry.is_dir);
        assert!(
            entries
                .iter()
                .any(|entry| entry.path == dir.path() && !entry.propagate),
            "ancestor traverse is not inheritable"
        );
        assert!(
            entries
                .iter()
                .any(|entry| entry.path == leaf && !entry.propagate),
            "a granted directory that parents another grant also gets no-inherit traverse"
        );
    }

    /// ACE list from a DACL SDDL. `AI` / `P` control flags and trailing NULs
    /// are not ACEs; Windows sets `AI` after an inherit/revoke pass.
    #[cfg(windows)]
    fn dacl_ace_list(sddl: &str) -> &str {
        let sddl = sddl.trim_matches('\0');
        match sddl.find('(') {
            Some(start) => sddl[start..].trim_end_matches('\0'),
            None => sddl,
        }
    }

    /// Job kill skips jail `Drop`. The host journal is the revoke that still
    /// runs, and it must leave a second session's SID in place.
    #[cfg(windows)]
    #[test]
    fn host_journal_revoke_is_idempotent_and_keeps_the_other_session() {
        let dir = tempfile::tempdir().expect("tempdir");
        let leaf = dir.path().join("install");
        std::fs::create_dir(&leaf).expect("leaf");
        let profile = dir.path().join("profile");
        std::fs::create_dir(&profile).expect("profile");
        let mut spec = crate::Spec::new("journal-live");
        spec.writes.push(leaf.clone());

        let session_a = AppContainerSession::create("journal-a").expect("profile a");
        let session_b = AppContainerSession::create("journal-b").expect("profile b");
        let journal_a = plan_acl_journal(
            &spec,
            session_a.package_sid(),
            None,
            std::slice::from_ref(&profile),
        );
        let journal_b = plan_acl_journal(
            &spec,
            session_b.package_sid(),
            None,
            std::slice::from_ref(&profile),
        );

        let before_child = {
            let child = leaf.join("inherited.txt");
            std::fs::write(&child, b"before").expect("child");
            let sddl = dacl_sddl(&child).expect("baseline child");
            std::fs::remove_file(&child).expect("remove baseline child");
            sddl
        };

        for entry in journal_a.iter().chain(journal_b.iter()) {
            if entry.propagate {
                let grant =
                    grant_path_access(&entry.package_sid, &entry.path, true).expect("leaf grant");
                // Forced supervisor death: the jail's Drop never runs.
                std::mem::forget(grant);
            } else if entry.is_dir {
                grant_directory_traverse_no_inherit(&entry.package_sid, &entry.path)
                    .expect("ancestor");
            }
        }

        let inherited = leaf.join("inherited.txt");
        std::fs::write(&inherited, b"after").expect("inherited");
        assert!(
            dacl_mentions_sid(&leaf, session_a.package_sid()).expect("leaf a"),
            "session A leaf grant missing"
        );
        assert!(
            dacl_mentions_sid(&leaf, session_b.package_sid()).expect("leaf b"),
            "session B leaf grant missing"
        );
        assert!(
            dacl_mentions_sid(&inherited, session_a.package_sid()).expect("inherited a"),
            "inheritable leaf ACE did not reach the new child"
        );
        assert!(
            dacl_mentions_sid(dir.path(), session_a.package_sid()).expect("ancestor a"),
            "ancestor traverse missing"
        );

        revoke_acl_journal(&journal_a).expect("revoke A");
        assert!(!dacl_mentions_sid(&leaf, session_a.package_sid()).expect("leaf a gone"));
        assert!(!dacl_mentions_sid(&inherited, session_a.package_sid()).expect("child a gone"));
        assert!(!dacl_mentions_sid(dir.path(), session_a.package_sid()).expect("ancestor a gone"));
        assert!(
            dacl_mentions_sid(&leaf, session_b.package_sid()).expect("leaf b stays"),
            "revoking A removed session B"
        );
        assert!(dacl_mentions_sid(&inherited, session_b.package_sid()).expect("child b stays"));
        revoke_acl_journal(&journal_a).expect("second revoke is idempotent");
        assert!(dacl_mentions_sid(&leaf, session_b.package_sid()).expect("B after second revoke"));

        // Injected launch failure: revoke a path that was never created.
        let mut partial = journal_b.clone();
        partial.push(AclJournalEntry {
            path: dir.path().join("missing-on-failed-launch"),
            package_sid: session_b.package_sid().to_string(),
            is_dir: true,
            propagate: true,
        });
        revoke_acl_journal(&partial).expect("missing path is success");
        assert!(!dacl_mentions_sid(&leaf, session_b.package_sid()).expect("B revoked"));
        assert!(!dacl_mentions_sid(&inherited, session_b.package_sid()).expect("child B revoked"));
        let fresh = leaf.join("after-revoke.txt");
        std::fs::write(&fresh, b"fresh").expect("fresh");
        assert_eq!(
            dacl_ace_list(&dacl_sddl(&fresh).expect("fresh dacl")),
            dacl_ace_list(&before_child),
            "inheritable leaf ACEs survived revoke"
        );
    }
}
