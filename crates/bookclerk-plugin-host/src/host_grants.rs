//! `HOST_ENV` and `HOST_FILES`: read-only host values a plugin asked for in
//! `[capabilities.host_env]` / `[capabilities.host_files]` and the operator
//! approved on the consent form.
//!
//! The host reads them itself, each time it opens the guest's entrypoints:
//!
//! - a name `N` comes only from the host variable `BOOKCLERK_PLUGIN_<ID>__N`,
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
//!   The checked path is then opened one folder at a time without following
//!   links ([`crate::no_follow`]), so a folder swapped after the check is
//!   not read.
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

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use bookclerk_plugin_abi::{bound_host_env, bound_host_files, HostValues};
use bookclerk_plugin_manifest::{host_env_variable, HostPath, PluginManifest};

use crate::consent::{granted_host_env, granted_host_files, PluginGrant};
use crate::host_paths::{resolve_host_path, ProtectedPaths};
use crate::no_follow::{open_resolved, Opened};

/// Shortest value in a host file (a token, a `key = value` value or a JSON
/// string) that is registered for log redaction. Shorter values (profile names,
/// regions) are left alone so logs stay readable; access keys and secrets are longer.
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
    /// Bookclerk's state files wherever the configuration keeps them (see
    /// [`crate::host_paths::state_files`]), out of reach as well.
    state_files: Vec<PathBuf>,
    /// Bookclerk's scratch folders (see
    /// [`crate::host_paths::scratch_folders`]), out of reach as well.
    scratch: Vec<PathBuf>,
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
            state_files: Vec::new(),
            scratch: Vec::new(),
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

    /// Also keeps `files` out of reach: the configuration file and database
    /// wherever the configuration puts them (see
    /// [`crate::host_paths::state_files`]).
    ///
    /// # Arguments
    ///
    /// * `files` - The state files.
    #[must_use]
    pub fn with_state_files(mut self, files: Vec<PathBuf>) -> Self {
        self.state_files = files;
        self
    }

    /// Also keeps `folders`, Bookclerk's scratch, out of reach (see
    /// [`crate::host_paths::scratch_folders`]).
    ///
    /// # Arguments
    ///
    /// * `folders` - The scratch folders.
    #[must_use]
    pub fn with_scratch(mut self, folders: Vec<PathBuf>) -> Self {
        self.scratch = folders;
        self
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
        let protected = ProtectedPaths::for_host(&self.files_dir, self.home.as_deref())
            .with_state_files(&self.state_files)
            .with_scratch(&self.scratch);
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
/// unreadable or non-UTF-8 entries are left out, and so is a folder with
/// more than [`MAX_HOST_FOLDER_ENTRIES`] entries. Files are kept within the
/// ABI's limits as they are read (see [`FileBudget`]); a file that would
/// pass them is never read.
fn read_host_files(
    paths: &[(String, Option<PathBuf>)],
    home: Option<&Path>,
    protected: &ProtectedPaths,
) -> HostValues {
    let mut budget = FileBudget::default();
    for (key, target) in paths {
        if budget.full() {
            break;
        }
        let Some(path) = target
            .clone()
            .or_else(|| HostPath::parse(key).and_then(|parsed| resolve_host_path(&parsed, home)))
        else {
            continue;
        };
        let Ok(path) = protected.check_host_file(&path) else {
            tracing::warn!(path = %key, "host file path is protected on this host; not read");
            continue;
        };
        // Opened once, following no link: what the check judged is what is
        // read, even in a folder something else can write.
        let folder = match open_resolved(&path) {
            Ok(Opened::File(file)) => {
                budget.read(key.clone(), file);
                continue;
            }
            Ok(Opened::Folder(folder)) => folder,
            Err(_) => continue,
        };
        let names = match folder.names(MAX_HOST_FOLDER_ENTRIES) {
            Ok(Some(names)) => sorted_utf8(names),
            Ok(None) => {
                tracing::warn!(path = %key, "host folder has too many entries; not read");
                continue;
            }
            Err(_) => continue,
        };
        for name in names {
            if budget.full() {
                break;
            }
            // A link inside an approved folder is judged where it points.
            let Ok(file) = protected.check_host_file(&path.join(&name)) else {
                continue;
            };
            match open_resolved(&file) {
                Ok(Opened::File(file)) => budget.read(format!("{key}/{name}"), file),
                Ok(Opened::Folder(_)) | Err(_) => {}
            }
        }
    }
    budget.values
}

/// Most entries a granted folder may hold for its files to be read; a
/// larger folder is skipped whole rather than read in an arbitrary part.
const MAX_HOST_FOLDER_ENTRIES: usize = 1024;

/// The names that are UTF-8, sorted, so the files read from a folder are the
/// same on every open.
fn sorted_utf8(names: Vec<std::ffi::OsString>) -> Vec<String> {
    let mut names: Vec<String> = names
        .into_iter()
        .filter_map(|name| name.into_string().ok())
        .collect();
    names.sort();
    names
}

/// The host files read so far, kept within the ABI's limits while they are
/// read, so a large folder never costs more memory than the limits allow
/// (the same rules as [`bound_host_files`], which still runs after).
#[derive(Default)]
struct FileBudget {
    /// The contents kept, by key.
    values: HostValues,
    /// Their total size in bytes, at most
    /// [`bookclerk_plugin_abi::MAX_HOST_FILES_TOTAL_BYTES`].
    total: u64,
}

impl FileBudget {
    /// Whether no further file can be kept.
    fn full(&self) -> bool {
        self.values.len() >= bookclerk_plugin_abi::MAX_HOST_FILE_ENTRIES
    }

    /// Reads `file` under `key` when it fits the per-file cap and what is
    /// left of the total; no more than that is read, whatever size the file
    /// states.
    fn read(&mut self, key: String, file: File) {
        let caps = (
            u64::try_from(bookclerk_plugin_abi::MAX_HOST_FILES_TOTAL_BYTES),
            u64::try_from(bookclerk_plugin_abi::MAX_HOST_FILE_BYTES),
        );
        let (Ok(total_cap), Ok(file_cap)) = caps else {
            return;
        };
        if self.full() {
            return;
        }
        let room = file_cap.min(total_cap.saturating_sub(self.total));
        let Some(text) = read_small_text(file, room) else {
            return;
        };
        self.total = self
            .total
            .saturating_add(u64::try_from(text.len()).unwrap_or(u64::MAX));
        self.values.insert(key, text);
    }
}

/// The UTF-8 contents of `file` when it holds at most `cap` bytes.
///
/// # Returns
///
/// `None` when the file is larger, unreadable or not UTF-8.
fn read_small_text(file: impl Read, cap: u64) -> Option<String> {
    let mut bytes = Vec::new();
    file.take(cap.saturating_add(1))
        .read_to_end(&mut bytes)
        .ok()?;
    if u64::try_from(bytes.len()).ok()? > cap {
        return None;
    }
    String::from_utf8(bytes).ok()
}

/// Registers the secrets a host file may hold for log redaction, without
/// assuming its format: the whole trimmed file (a bare token), each long
/// `key = value` value with and without an inline comment (AWS
/// `credentials` / `config` and other INI or `.env` files), each long line
/// that is not a section or a comment, and each long string in a JSON file.
///
/// # Arguments
///
/// * `text` - File contents.
fn register_file_secrets(text: &str) {
    let register = |value: &str| {
        let value = value.trim().trim_matches('"').trim_matches('\'');
        if value.len() >= MIN_FILE_SECRET_LEN {
            bookclerk_config::register_secret(value);
        }
    };
    register(text);
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(['[', '#', ';']) {
            continue;
        }
        let value = line.split_once('=').map_or(line, |(_, value)| value);
        register(value);
        // An INI value may end in a comment (`secret ; note`), which the
        // credential parsers drop: register the value without it too.
        register(without_trailing_comment(value));
    }
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(text) {
        register_json_strings(&json, &register);
    }
}

/// `value` cut before its first `;` or `#` that follows whitespace, the
/// inline-comment rule of the INI readers (AWS's included).
fn without_trailing_comment(value: &str) -> &str {
    let mut previous_space = false;
    for (at, c) in value.char_indices() {
        if previous_space && (c == ';' || c == '#') {
            return &value[..at];
        }
        previous_space = c.is_whitespace();
    }
    value
}

/// Calls `register` with every string inside `value`.
fn register_json_strings(value: &serde_json::Value, register: &impl Fn(&str)) {
    match value {
        serde_json::Value::String(text) => register(text),
        serde_json::Value::Array(items) => {
            for item in items {
                register_json_strings(item, register);
            }
        }
        serde_json::Value::Object(fields) => {
            for field in fields.values() {
                register_json_strings(field, register);
            }
        }
        serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::Number(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::consent::consent_request_alias;

    /// A source with no end, as a file that grows while it is read or states
    /// no size, is read no further than the cap.
    #[test]
    fn an_endless_file_is_read_no_further_than_the_cap() {
        assert_eq!(read_small_text(std::io::repeat(b'a'), 64), None);
        assert_eq!(read_small_text(&b"abcd"[..], 4).as_deref(), Some("abcd"));
        assert_eq!(read_small_text(&b"abcde"[..], 4), None);
    }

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
            "BOOKCLERK_PLUGIN_S3__AWS_PROFILE" => Some("prod".into()),
            "BOOKCLERK_PLUGIN_S3__AWS_REGION" => Some("eu-west-1".into()),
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

    /// Reads `~/.aws` (and `~/.missing`) from `home` with every path granted.
    fn read_home(home: &Path) -> HostValues {
        let m = manifest();
        let grant = consent_request_alias(&m);
        let files_dir = tempfile::tempdir().expect("files");
        let grants =
            HostGrants::granted_with_home(&m, &grant, files_dir.path(), Some(home.to_path_buf()))
                .expect("granted");
        grants.read_with(|_| None).1
    }

    #[test]
    fn a_folder_is_read_within_the_limits_and_a_crowded_one_not_at_all() {
        let home = tempfile::tempdir().expect("home");
        let aws = home.path().join(".aws");
        std::fs::create_dir_all(&aws).expect("dir");
        let size = bookclerk_plugin_abi::MAX_HOST_FILE_BYTES;
        for i in 0..5 {
            std::fs::write(aws.join(format!("f{i}")), "x".repeat(size)).expect("file");
        }
        let files = read_home(home.path());
        // 32 KiB in total holds two 16 KiB files: the first two by name.
        assert_eq!(
            files.keys().map(String::as_str).collect::<Vec<_>>(),
            ["~/.aws/f0", "~/.aws/f1"]
        );

        for i in 0..MAX_HOST_FOLDER_ENTRIES {
            std::fs::write(aws.join(format!("n{i:05}")), "v").expect("file");
        }
        assert!(
            read_home(home.path()).is_empty(),
            "a crowded folder is skipped"
        );
    }

    #[test]
    fn the_budget_stops_at_the_entry_limit() {
        let home = tempfile::tempdir().expect("home");
        let aws = home.path().join(".aws");
        std::fs::create_dir_all(&aws).expect("dir");
        for i in 0..bookclerk_plugin_abi::MAX_HOST_FILE_ENTRIES + 10 {
            std::fs::write(aws.join(format!("f{i:03}")), "v").expect("file");
        }
        let files = read_home(home.path());
        assert_eq!(files.len(), bookclerk_plugin_abi::MAX_HOST_FILE_ENTRIES);
        assert!(files.contains_key("~/.aws/f000"));
    }

    #[test]
    fn tokens_and_json_strings_in_host_files_are_redacted() {
        let home = tempfile::tempdir().expect("home");
        let aws = home.path().join(".aws");
        std::fs::create_dir_all(&aws).expect("dir");
        std::fs::write(aws.join("token"), "bare-token-0123456789abcdef\n").expect("token");
        std::fs::write(
            aws.join("sso.json"),
            r#"{"accessToken":"json-secret-0123456789abcdef","expires":["list-secret-0123456789abcdef"],"n":1}"#,
        )
        .expect("json");
        std::fs::write(
            aws.join("env"),
            "# comment\n[section-name-long-enough]\nline-secret-0123456789abcdef\nSHORT=ab\nkey = noted-secret-0123456789abcdef ; rotated in May\n",
        )
        .expect("env");
        let files = read_home(home.path());
        assert_eq!(files.len(), 3);
        let samples = [
            "bare-token-0123456789abcdef",
            "json-secret-0123456789abcdef",
            "list-secret-0123456789abcdef",
            "line-secret-0123456789abcdef",
            "noted-secret-0123456789abcdef",
        ];
        // The assertion names the sample by index, never by its text.
        for (index, sample) in samples.iter().enumerate() {
            let redacted = bookclerk_config::redact_str(&format!("got {sample}"));
            assert!(
                redacted == format!("got {}", bookclerk_config::REDACTED),
                "sample {index} was not redacted"
            );
        }
        assert_eq!(
            bookclerk_config::redact_str("[section-name-long-enough]"),
            "[section-name-long-enough]"
        );
    }

    #[cfg(unix)]
    #[test]
    fn protected_paths_and_links_out_of_a_folder_are_never_read() {
        let home = tempfile::tempdir().expect("home");
        let files_dir = tempfile::tempdir().expect("files");
        // Not under the system temporary folder: on macOS that is in
        // `/var/folders`, and a manifest may not name a path under `/var`.
        let mounted = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).expect("mounted drive");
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
