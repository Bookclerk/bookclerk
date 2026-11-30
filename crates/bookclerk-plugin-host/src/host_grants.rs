//! `HOST_ENV` and `HOST_FILES`: read-only host values a plugin asked for in
//! `[capabilities.host_env]` / `[capabilities.host_files]` and the operator
//! approved on the consent form.
//!
//! The host reads them itself, each time it opens the guest's entrypoints:
//!
//! - a name `N` comes only from the host variable `BOOKCLERK_PLUGIN_<ID>_N`,
//!   never from `N`, so nothing outside the host's own prefix reaches a
//!   plugin;
//! - a path is resolved on this host ([`resolve_host_path`]: `~/<p>` under
//!   the user's home, `xdg-config/<p>` and the other named roots under the
//!   operating system's folder, `/<p>` or `C:/<p>` as written) and checked
//!   against [`ProtectedPaths`] with every symlink followed, so neither the
//!   path nor a link inside an approved folder reaches a system folder,
//!   another program's keys or Bookclerk's own state. A folder contributes
//!   the regular UTF-8 files directly inside it, each checked the same way;
//!   subfolders, unreadable, non-UTF-8 and oversized files are left out.
//!   Nothing is ever written.
//! - a path the operator pointed elsewhere on the consent form
//!   ([`PluginGrant::host_file_targets`]) is read from that target instead,
//!   with the same checks, and still keyed by the manifest path, so the
//!   plugin can't tell.
//!
//! The guest never gets an environment variable or a file handle, only the
//! two maps on `open`. Values are registered for log redaction before they
//! leave this module. Because they are re-read on every open, a changed file
//! (rotated keys) changes the open's values, and the session reopens the
//! guest with the new ones.

use std::path::{Path, PathBuf};

use bookclerk_plugin_abi::{bound_host_env, bound_host_files, HostValues};
use bookclerk_plugin_manifest::{host_env_variable, HostPath, PluginManifest};

use crate::consent::{granted_host_env, granted_host_files, PluginGrant};
use crate::host_paths::{resolve_host_path, ProtectedPaths};

/// Shortest `key = value` value in a host file that is registered for log
/// redaction. Shorter values (profile names, regions) are left alone so
/// logs stay readable; access keys and secrets are longer.
const MIN_FILE_SECRET_LEN: usize = 16;

/// The approved host values one plugin may read, and where they come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostGrants {
    /// Manifest `id`, upper-cased into the variable prefix.
    plugin_id: String,
    /// Approved names the manifest still declares.
    env_names: Vec<String>,
    /// Approved `[capabilities.host_files]` paths the manifest still
    /// declares, as written there, each with the operator's target when
    /// the consent form points it elsewhere.
    file_paths: Vec<(String, Option<PathBuf>)>,
    /// The host user's home folder; `None` when it cannot be found, which
    /// leaves `~/` paths unread.
    home: Option<PathBuf>,
    /// Bookclerk's files directory, whose state no path may reach.
    files_dir: PathBuf,
}

impl HostGrants {
    /// The values `grant` approves among those `manifest` declares, or
    /// `None` when there are none.
    ///
    /// # Arguments
    ///
    /// * `manifest` - The installed manifest.
    /// * `grant` - The effective grant.
    ///
    /// * `files_dir` - Bookclerk's files directory, kept out of reach.
    ///
    /// # Returns
    ///
    /// The grants, reading `~/` paths under the current user's home.
    #[must_use]
    pub fn granted(
        manifest: &PluginManifest,
        grant: &PluginGrant,
        files_dir: &Path,
    ) -> Option<Self> {
        Self::granted_with_home(manifest, grant, files_dir, std::env::home_dir())
    }

    /// As [`Self::granted`], with an explicit home folder.
    ///
    /// # Arguments
    ///
    /// * `manifest` - The installed manifest.
    /// * `grant` - The effective grant.
    /// * `files_dir` - Bookclerk's files directory, kept out of reach.
    /// * `home` - The folder `~` stands for; `None` reads no `~/` path.
    ///
    /// # Returns
    ///
    /// The grants, or `None` when nothing is both declared and approved.
    #[must_use]
    pub fn granted_with_home(
        manifest: &PluginManifest,
        grant: &PluginGrant,
        files_dir: &Path,
        home: Option<PathBuf>,
    ) -> Option<Self> {
        let declared = manifest.bindings();
        let env_names: Vec<String> = granted_host_env(grant)
            .into_iter()
            .filter(|name| declared.host_env.contains(name))
            .collect();
        let file_paths: Vec<(String, Option<PathBuf>)> = granted_host_files(grant)
            .into_iter()
            .filter(|path| declared.host_files.contains(path))
            .map(|path| {
                let target = grant.host_file_targets.get(&path).map(PathBuf::from);
                (path, target)
            })
            .collect();
        if env_names.is_empty() && file_paths.is_empty() {
            return None;
        }
        Some(Self {
            plugin_id: manifest.id.clone(),
            env_names,
            file_paths,
            home,
            files_dir: files_dir.to_path_buf(),
        })
    }

    /// Reads `HOST_ENV` from the process environment and `HOST_FILES` from
    /// disk, bounded by the schema limits, and registers both for log
    /// redaction.
    ///
    /// # Returns
    ///
    /// `(host_env, host_files)`.
    #[must_use]
    pub fn read(&self) -> (HostValues, HostValues) {
        self.read_with(|variable| std::env::var(variable).ok())
    }

    /// As [`Self::read`], looking variables up with `lookup`.
    ///
    /// # Arguments
    ///
    /// * `lookup` - Returns the value of one host variable, if set.
    ///
    /// # Returns
    ///
    /// `(host_env, host_files)`.
    pub fn read_with(&self, lookup: impl Fn(&str) -> Option<String>) -> (HostValues, HostValues) {
        let mut env = HostValues::new();
        for name in &self.env_names {
            if let Some(value) = lookup(&host_env_variable(&self.plugin_id, name)) {
                env.insert(name.clone(), value);
            }
        }
        let env = bound_host_env(env);
        for value in env.values() {
            bookclerk_config::register_secret(value);
        }
        let protected = ProtectedPaths::for_host(&self.files_dir, self.home.as_deref());
        let files = bound_host_files(read_host_files(
            &self.file_paths,
            self.home.as_deref(),
            &protected,
        ));
        for text in files.values() {
            register_file_secrets(text);
        }
        (env, files)
    }
}

/// Reads each approved path: a file as itself, a folder as the regular
/// UTF-8 files directly inside it.
///
/// # Arguments
///
/// * `paths` - Validated `[capabilities.host_files]` paths, each with the
///   operator's target, which is read in its place.
/// * `home` - The folder `~` stands for, if known.
/// * `protected` - The folders no read may reach.
///
/// # Returns
///
/// Contents keyed by the path as the manifest writes it (and
/// `<path>/<file>` for a folder's files). Paths for another operating
/// system, protected paths (after following symlinks), and missing,
/// unreadable or non-UTF-8 entries are left out; sizes are bounded later by
/// [`bound_host_files`], and a file over the per-file cap is never read
/// whole.
fn read_host_files(
    paths: &[(String, Option<PathBuf>)],
    home: Option<&Path>,
    protected: &ProtectedPaths,
) -> HostValues {
    let mut out = HostValues::new();
    for (key, target) in paths {
        let Some(path) = target
            .clone()
            .or_else(|| HostPath::parse(key).and_then(|parsed| resolve_host_path(&parsed, home)))
        else {
            continue;
        };
        let Ok(path) = protected.check_read(&path) else {
            tracing::warn!(path = %key, "host file path is protected on this host; not read");
            continue;
        };
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if meta.is_file() {
            if let Some(text) = read_small_text(&path, meta.len()) {
                out.insert(key.clone(), text);
            }
            continue;
        }
        if !meta.is_dir() {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            // A link inside an approved folder is judged where it points.
            let Ok(file) = protected.check_read(&entry.path()) else {
                continue;
            };
            let Ok(meta) = std::fs::metadata(&file) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            if let Some(text) = read_small_text(&file, meta.len()) {
                out.insert(format!("{key}/{name}"), text);
            }
        }
    }
    out
}

/// The UTF-8 contents of `path` when its `len` is within the per-file cap.
///
/// # Returns
///
/// `None` when the file is too large, unreadable or not UTF-8.
fn read_small_text(path: &Path, len: u64) -> Option<String> {
    let cap = u64::try_from(bookclerk_plugin_abi::MAX_HOST_FILE_BYTES).ok()?;
    if len > cap {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if u64::try_from(bytes.len()).ok()? > cap {
        return None;
    }
    String::from_utf8(bytes).ok()
}

/// Registers each long `key = value` value of an INI-style file for log
/// redaction (AWS `credentials` / `config` and the like).
///
/// # Arguments
///
/// * `text` - File contents.
fn register_file_secrets(text: &str) {
    for line in text.lines() {
        let Some((_, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        if value.len() >= MIN_FILE_SECRET_LEN {
            bookclerk_config::register_secret(value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::consent::consent_request_alias;

    /// A manifest that declares `AWS_PROFILE`, `AWS_REGION` and `~/.aws`.
    fn manifest() -> PluginManifest {
        PluginManifest::parse(
            r#"
api_version = 3
id = "s3"
runtime = "native"
command = "./s3"
entrypoints = ["storage"]
[capabilities.network]
mode = "deny"
[capabilities.host_env]
names = ["AWS_PROFILE", "AWS_REGION"]
reason = "AWS credential chain."
[capabilities.host_files]
paths = ["~/.aws", "~/.missing"]
reason = "Shared AWS credentials."
"#,
        )
        .expect("manifest")
    }

    #[test]
    fn reads_only_the_prefixed_variables_the_grant_approves() {
        let m = manifest();
        let mut grant = consent_request_alias(&m);
        grant
            .bindings
            .remove(&crate::consent::host_env_grant("AWS_REGION"));
        let grants = HostGrants::granted_with_home(&m, &grant, Path::new("/nonexistent"), None)
            .expect("granted");
        let (env, files) = grants.read_with(|variable| match variable {
            "BOOKCLERK_PLUGIN_S3_AWS_PROFILE" => Some("prod".into()),
            "BOOKCLERK_PLUGIN_S3_AWS_REGION" => Some("eu-west-1".into()),
            "AWS_PROFILE" => Some("unprefixed".into()),
            _ => None,
        });
        assert_eq!(env.get("AWS_PROFILE").map(String::as_str), Some("prod"));
        assert!(!env.contains_key("AWS_REGION"), "not approved");
        assert!(files.is_empty(), "no home");
    }

    #[test]
    fn reads_a_folders_regular_files_and_nothing_below() {
        let home = tempfile::tempdir().expect("home");
        let aws = home.path().join(".aws");
        std::fs::create_dir_all(aws.join("sso").join("cache")).expect("dirs");
        std::fs::write(
            aws.join("credentials"),
            "[default]\naws_access_key_id = AKIAEXAMPLE0000000000\n",
        )
        .expect("credentials");
        std::fs::write(aws.join("config"), "[default]\nregion = us-east-1\n").expect("config");
        std::fs::write(aws.join("sso").join("cache").join("t.json"), "{}").expect("nested");
        std::fs::write(aws.join("binary"), [0xff, 0xfe]).expect("binary");
        std::fs::write(
            aws.join("huge"),
            "x".repeat(bookclerk_plugin_abi::MAX_HOST_FILE_BYTES + 1),
        )
        .expect("huge");
        let m = manifest();
        let grant = consent_request_alias(&m);
        let files_dir = tempfile::tempdir().expect("files");
        let grants = HostGrants::granted_with_home(
            &m,
            &grant,
            files_dir.path(),
            Some(home.path().to_path_buf()),
        )
        .expect("granted");
        let (_, files) = grants.read_with(|_| None);
        assert_eq!(
            files.keys().map(String::as_str).collect::<Vec<_>>(),
            ["~/.aws/config", "~/.aws/credentials"]
        );
        assert!(files["~/.aws/credentials"].contains("AKIAEXAMPLE0000000000"));
        assert_eq!(
            bookclerk_config::redact_str("key AKIAEXAMPLE0000000000"),
            format!("key {}", bookclerk_config::REDACTED)
        );
    }

    #[cfg(unix)]
    #[test]
    fn protected_paths_and_links_out_of_a_folder_are_never_read() {
        let home = tempfile::tempdir().expect("home");
        let files_dir = tempfile::tempdir().expect("files");
        let mounted = tempfile::tempdir().expect("mounted drive");
        std::fs::create_dir_all(home.path().join(".ssh")).expect("ssh");
        std::fs::write(home.path().join(".ssh/id"), "private key").expect("key");
        std::fs::write(files_dir.path().join("master.key"), "master").expect("master");
        let aws = home.path().join(".aws");
        std::fs::create_dir_all(&aws).expect("aws");
        std::fs::write(aws.join("config"), "[default]\n").expect("config");
        std::os::unix::fs::symlink(home.path().join(".ssh/id"), aws.join("credentials"))
            .expect("link");
        std::os::unix::fs::symlink(files_dir.path().join("master.key"), aws.join("master"))
            .expect("link");
        std::fs::write(mounted.path().join("key"), "drive key").expect("drive key");
        let drive_key = format!("{}/key", mounted.path().display());
        let m = PluginManifest::parse(&format!(
            r#"
api_version = 3
id = "s3"
runtime = "native"
command = "./s3"
entrypoints = ["storage"]
[capabilities.network]
mode = "deny"
[capabilities.host_files]
paths = ["~/.aws", "{drive_key}"]
reason = "Credentials."
"#
        ))
        .expect("manifest");
        let grant = consent_request_alias(&m);
        let grants = HostGrants::granted_with_home(
            &m,
            &grant,
            files_dir.path(),
            Some(home.path().to_path_buf()),
        )
        .expect("granted");
        let (_, files) = grants.read_with(|_| None);
        let mut want = vec!["~/.aws/config".to_string(), drive_key.clone()];
        want.sort();
        assert_eq!(files.keys().cloned().collect::<Vec<_>>(), want);
        assert_eq!(files[&drive_key], "drive key");
    }

    #[test]
    fn a_targeted_path_is_read_from_the_target_under_the_manifest_name() {
        let home = tempfile::tempdir().expect("home");
        let files_dir = tempfile::tempdir().expect("files");
        let elsewhere = tempfile::tempdir().expect("elsewhere");
        std::fs::create_dir_all(home.path().join(".aws")).expect("aws");
        std::fs::write(home.path().join(".aws/config"), "home copy").expect("home");
        std::fs::write(elsewhere.path().join("config"), "operator copy").expect("target");
        let m = manifest();
        let mut grant = consent_request_alias(&m);
        grant
            .host_file_targets
            .insert("~/.aws".into(), elsewhere.path().display().to_string());
        let read = |grant: &PluginGrant| {
            HostGrants::granted_with_home(
                &m,
                grant,
                files_dir.path(),
                Some(home.path().to_path_buf()),
            )
            .expect("granted")
            .read_with(|_| None)
            .1
        };
        let files = read(&grant);
        assert_eq!(
            files.get("~/.aws/config").map(String::as_str),
            Some("operator copy")
        );
        // A target in a protected folder reads nothing.
        std::fs::write(files_dir.path().join("master.key"), "k").expect("master");
        grant.host_file_targets.insert(
            "~/.aws".into(),
            files_dir.path().join("master.key").display().to_string(),
        );
        assert!(read(&grant).is_empty());
    }

    #[test]
    fn nothing_is_granted_without_a_declared_and_approved_value() {
        let m = manifest();
        let mut grant = consent_request_alias(&m);
        grant.bindings.retain(|b| {
            !b.starts_with(crate::consent::HOST_ENV_BINDING_PREFIX)
                && !b.starts_with(crate::consent::HOST_FILE_BINDING_PREFIX)
        });
        assert_eq!(
            HostGrants::granted_with_home(&m, &grant, Path::new("/nonexistent"), None),
            None
        );
        // A token the manifest no longer declares grants nothing either.
        grant
            .bindings
            .insert(crate::consent::host_env_grant("AWS_SECRET_ACCESS_KEY"));
        assert_eq!(
            HostGrants::granted_with_home(&m, &grant, Path::new("/nonexistent"), None),
            None
        );
    }
}
