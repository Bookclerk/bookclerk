//! Signs the programs of a package for the system it is for.
//!
//! The programs nested in a package are signed here, before a plugin's
//! receipt and any archive record their digests: the bundler signs the app
//! and the installer around them, but leaves what is inside as it was.
//!
//! - **macOS**: every program gets the hardened runtime, which notarization
//!   asks for. `APPLE_SIGNING_IDENTITY` names the certificate, as for the
//!   Tauri CLI. Without it the signature is ad hoc: it names nobody, but the
//!   package runs under the same rules as a signed one, so each build tests
//!   them.
//! - **Windows**: only with [`WINDOWS_THUMBPRINT`], the certificate in the
//!   user's store.
//! - **Linux**: packages carry no signature inside.

use std::ffi::OsString;
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};
use walkdir::WalkDir;

/// Environment variable with the name of the macOS certificate.
const APPLE_IDENTITY: &str = "APPLE_SIGNING_IDENTITY";

/// Environment variable with the SHA-1 thumbprint of the Windows certificate.
const WINDOWS_THUMBPRINT: &str = "BOOKCLERK_WINDOWS_SIGN_THUMBPRINT";

/// Environment variable with the address of the time-stamping server that
/// Windows signatures use; without it they end with the certificate.
const WINDOWS_TIMESTAMP: &str = "BOOKCLERK_WINDOWS_SIGN_TIMESTAMP_URL";

/// `codesign`'s name for a signature without a certificate.
const AD_HOC: &str = "-";

/// The program formats that carry a signature.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Format {
    /// macOS programs and libraries.
    MachO,
    /// Windows programs and libraries.
    Pe,
}

/// Signs every program under `dir`, as this system wants it.
///
/// # Arguments
///
/// * `root` - Cargo workspace root directory.
/// * `dir` - The part of a package to sign. Nothing may have recorded its
///   files' digests yet.
///
/// # Errors
///
/// Returns an error when a file can't be read or signed.
pub(crate) fn sign_programs(root: &Path, dir: &Path) -> Result<()> {
    if cfg!(target_os = "macos") {
        let identity = env(APPLE_IDENTITY).unwrap_or_else(|| AD_HOC.to_owned());
        for file in programs(dir, Format::MachO)? {
            run(Command::new("codesign").args(codesign_args(root, &identity, &file)))?;
        }
    } else if cfg!(target_os = "windows") {
        if let Some(thumbprint) = env(WINDOWS_THUMBPRINT) {
            sign_windows(root, dir, &thumbprint)?;
        }
    }
    Ok(())
}

/// The Tauri configuration that makes the bundler sign the Windows app,
/// installer and uninstaller with the same certificate, or `None` when none is
/// set.
pub(crate) fn windows_bundle_config() -> Option<String> {
    env(WINDOWS_THUMBPRINT).map(|thumbprint| {
        let timestamp = env(WINDOWS_TIMESTAMP);
        windows_config(&thumbprint, timestamp.as_deref())
    })
}

/// [`windows_bundle_config`] for a certificate and a time-stamping server.
fn windows_config(thumbprint: &str, timestamp: Option<&str>) -> String {
    serde_json::json!({ "bundle": { "windows": {
        "certificateThumbprint": thumbprint,
        "digestAlgorithm": "sha256",
        "timestampUrl": timestamp,
        "tsp": timestamp.is_some(),
    } } })
    .to_string()
}

/// `codesign`'s arguments for one program.
///
/// Only `workerd` may compile code while it runs. A certificate's signature
/// also gets Apple's timestamp, without which it can't be notarized.
fn codesign_args(root: &Path, identity: &str, file: &Path) -> Vec<OsString> {
    let timestamp = if identity == AD_HOC {
        "--timestamp=none"
    } else {
        "--timestamp"
    };
    let mut args: Vec<OsString> = ["--force", "--options", "runtime", timestamp, "--sign"]
        .map(OsString::from)
        .to_vec();
    args.push(identity.into());
    if file.file_name().is_some_and(|name| name == "workerd") {
        args.push("--entitlements".into());
        args.push(root.join("packaging/sign/workerd.entitlements").into());
    }
    args.push(file.into());
    args
}

/// Signs the Windows programs under `dir` in one PowerShell call, which takes
/// their paths from a file: a command line is too short for them.
fn sign_windows(root: &Path, dir: &Path, thumbprint: &str) -> Result<()> {
    let files = programs(dir, Format::Pe)?;
    if files.is_empty() {
        return Ok(());
    }
    let mut text = String::new();
    for file in &files {
        let path = file
            .to_str()
            .with_context(|| format!("not a Unicode path: {}", file.display()))?;
        text.push_str(path);
        text.push('\n');
    }
    let list = root.join("target").join("sign-list.txt");
    fs::write(&list, text).with_context(|| format!("write {}", list.display()))?;
    let mut cmd = Command::new("powershell");
    cmd.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(root.join("packaging").join("sign").join("windows.ps1"))
        .args(["-Thumbprint", thumbprint, "-List"])
        .arg(&list);
    if let Some(url) = env(WINDOWS_TIMESTAMP) {
        cmd.args(["-Timestamp", &url]);
    }
    run(&mut cmd)
}

/// The value of an environment variable, unless it is unset or empty, as a
/// secret nobody set is.
fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

/// Every regular file of `format` under `dir`, sorted.
fn programs(dir: &Path, format: Format) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in WalkDir::new(dir) {
        let entry = entry.with_context(|| format!("read {}", dir.display()))?;
        if entry.file_type().is_file() && program_format(entry.path())? == Some(format) {
            found.push(entry.into_path());
        }
    }
    found.sort();
    Ok(found)
}

/// What kind of program a file is, by how it starts; `None` for any other
/// file.
fn program_format(path: &Path) -> Result<Option<Format>> {
    let mut start = Vec::with_capacity(4);
    fs::File::open(path)
        .and_then(|file| file.take(4).read_to_end(&mut start))
        .with_context(|| format!("read {}", path.display()))?;
    Ok(match start.as_slice() {
        // 64-bit, and one file for several architectures. Java's class files
        // start like the latter, and no package has one.
        [0xcf, 0xfa, 0xed, 0xfe] | [0xca, 0xfe, 0xba, 0xbe] => Some(Format::MachO),
        [b'M', b'Z', ..] => Some(Format::Pe),
        _ => None,
    })
}

/// Runs a signing command.
///
/// # Errors
///
/// Returns an error when it can't start or fails.
fn run(cmd: &mut Command) -> Result<()> {
    let program = cmd.get_program().to_string_lossy().into_owned();
    let status = cmd
        .status()
        .with_context(|| format!("run {program} to sign a program"))?;
    if !status.success() {
        bail!("{program} could not sign a program ({status})");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_workerd_may_compile_code() {
        let root = Path::new("/workspace");
        let args = |identity, file| -> Vec<String> {
            codesign_args(root, identity, Path::new(file))
                .into_iter()
                .map(|arg| arg.into_string().unwrap())
                .collect()
        };
        assert_eq!(
            args("-", "/b/bookclerk-jail"),
            [
                "--force",
                "--options",
                "runtime",
                "--timestamp=none",
                "--sign",
                "-",
                "/b/bookclerk-jail"
            ]
        );
        let workerd = args("Developer ID Application: Someone (TEAM)", "/b/workerd");
        assert!(workerd.contains(&"--timestamp".to_owned()));
        assert_eq!(workerd[6], "--entitlements");
        assert!(root.join("packaging").join("sign") == Path::new(&workerd[7]).parent().unwrap());
        assert!(!args("-", "/b/bookclerk-workerd").contains(&"--entitlements".to_owned()));
    }

    #[test]
    fn programs_are_found_by_what_they_are() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("plugins/one");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("guest"), [0xcf, 0xfa, 0xed, 0xfe, 0]).unwrap();
        fs::write(dir.path().join("host.exe"), b"MZ\x90\0").unwrap();
        fs::write(dir.path().join("LICENSE"), b"text").unwrap();
        fs::write(dir.path().join("empty"), b"").unwrap();
        let found = |format| programs(dir.path(), format).unwrap();
        assert_eq!(found(Format::MachO), [nested.join("guest")]);
        assert_eq!(found(Format::Pe), [dir.path().join("host.exe")]);
    }

    #[test]
    fn the_bundler_signs_with_the_same_certificate() {
        let config: serde_json::Value =
            serde_json::from_str(&windows_config("AB12", Some("http://time.example"))).unwrap();
        let windows = &config["bundle"]["windows"];
        assert_eq!(windows["certificateThumbprint"], "AB12");
        assert_eq!(windows["digestAlgorithm"], "sha256");
        assert_eq!(windows["timestampUrl"], "http://time.example");
    }

    #[test]
    fn the_app_is_signed_without_a_certificate_too() {
        // Else a build without one would not test the hardened runtime.
        let text = include_str!("../../bookclerk-desktop/tauri.packaging.macos.json");
        let config: serde_json::Value = serde_json::from_str(text).unwrap();
        assert_eq!(config["bundle"]["macOS"]["signingIdentity"], AD_HOC);
        assert_ne!(config["bundle"]["macOS"]["hardenedRuntime"], false);
    }
}
