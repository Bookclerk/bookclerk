//! Release packaging aligned with `docs/plugins/registry.md` artifact naming.

use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use flate2::write::GzEncoder;
use flate2::Compression;
use sha2::{Digest, Sha256};
use walkdir::WalkDir;
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

use crate::ensure_ui_dist;
use crate::notices::{
    require_license_files, write_license_files, write_plugin_license_files, Contents,
};
use crate::plugins::{self, BuildSelection};
use crate::signing::{sign_programs, windows_bundle_config};

/// `(cargo package, on-disk binary name)` for host + helper archives from default-members.
fn host_binaries(root: &Path) -> Result<Vec<(String, String)>> {
    let pkgs = plugins::packages_for(
        root,
        BuildSelection {
            platform: true,
            ..Default::default()
        },
    )?;
    // Only hosts/helpers — not platform plugin guest packages.
    let guest_pkgs: std::collections::HashSet<_> = plugins::discover_platform(root)?
        .into_iter()
        .filter_map(|g| g.package)
        .collect();
    let mut out = Vec::new();
    for pkg in pkgs {
        if guest_pkgs.contains(&pkg) {
            continue;
        }
        let bin = match pkg.as_str() {
            "bookclerk-cli" => "bookclerk".to_string(),
            other => other.to_string(),
        };
        out.push((pkg, bin));
    }
    Ok(out)
}

/// Host rustc target triple for the machine running the packager.
///
/// Prefer [`bookclerk_target`] for new archive filenames. This remains for
/// callers that still speak rustc triples; [`normalize_bookclerk_target`] maps
/// either form onto a Bookclerk target name.
#[must_use]
pub fn host_target_triple() -> &'static str {
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        "x86_64-unknown-linux-gnu"
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        "aarch64-unknown-linux-gnu"
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        "x86_64-apple-darwin"
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        "aarch64-apple-darwin"
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        "x86_64-pc-windows-msvc"
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        "aarch64-pc-windows-msvc"
    } else {
        "unknown"
    }
}

/// Canonical Bookclerk artifact target for the host (e.g. `linux-x64-gnu`).
#[must_use]
pub fn bookclerk_target() -> &'static str {
    normalize_bookclerk_target(host_target_triple()).unwrap_or("unknown")
}

/// Map a Bookclerk target or legacy rustc triple to a Bookclerk target name.
///
/// # Arguments
///
/// * `triple_or_target` - String `triple_or_target` for this call.
///
/// # Returns
///
/// `Some(...)` when found / applicable; otherwise `None`.
#[must_use]
pub fn normalize_bookclerk_target(triple_or_target: &str) -> Option<&'static str> {
    match triple_or_target {
        "linux-x64-gnu" | "x86_64-unknown-linux-gnu" => Some("linux-x64-gnu"),
        "linux-arm64-gnu" | "aarch64-unknown-linux-gnu" => Some("linux-arm64-gnu"),
        "macos-x64" | "x86_64-apple-darwin" => Some("macos-x64"),
        "macos-arm64" | "aarch64-apple-darwin" => Some("macos-arm64"),
        "windows-x64" | "x86_64-pc-windows-msvc" => Some("windows-x64"),
        "windows-arm64" | "aarch64-pc-windows-msvc" => Some("windows-arm64"),
        _ => None,
    }
}

/// Whether archives for this Bookclerk target (or rustc triple) use `.zip`.
///
/// # Arguments
///
/// * `triple_or_target` - String `triple_or_target` for this call.
///
/// # Returns
///
/// `true` when the predicate holds.
#[must_use]
pub fn uses_zip_archive(triple_or_target: &str) -> bool {
    match normalize_bookclerk_target(triple_or_target) {
        Some(t) => t.starts_with("windows-"),
        None => cfg!(target_os = "windows"),
    }
}

/// Packages discovered plugin guests into the release artifacts directory,
/// each with the license files of what it contains.
///
/// # Arguments
///
/// * `root` - Cargo workspace root directory.
/// * `out_dir` - Filesystem path (`out_dir`).
/// * `version` - String `version` for this call.
///
/// # Returns
///
/// The successful result value for this operation.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
///
/// # Panics
///
/// Panics when an internal invariant does not hold.
pub fn package_plugins(root: &Path, out_dir: &Path, version: &str) -> Result<()> {
    let staged = root.join("target").join("plugin-artifacts-pack");
    plugins::stage_optional_for_pack(root, &staged, true)?;
    fs::create_dir_all(out_dir).with_context(|| format!("create {}", out_dir.display()))?;

    let target = bookclerk_target();
    let mut checksums = String::new();
    for guest in plugins::discover_optional(root)? {
        let plugin_dir = staged.join(plugins::guest_install_leaf(&guest)?);
        let crate_name = guest
            .package
            .clone()
            .unwrap_or_else(|| format!("bookclerk-plugin-{}", guest.id));
        let archive = archive_path(out_dir, &crate_name, version, target);
        sign_programs(root, &plugin_dir)?;
        write_plugin_license_files(root, &plugin_dir, &guest, version)?;
        write_plugin_archive(&plugin_dir, &archive)?;
        let digest = sha256_file(&archive)?;
        checksums.push_str(&format!(
            "{digest}  {}\n",
            archive
                .file_name()
                .unwrap_or(archive.as_os_str())
                .to_string_lossy()
        ));
        eprintln!("packaged {} -> {}", crate_name, archive.display());
    }
    let sums_path = out_dir.join("SHA256SUMS");
    fs::write(&sums_path, checksums).with_context(|| format!("write {}", sums_path.display()))?;
    eprintln!("wrote {}", sums_path.display());
    Ok(())
}

/// Packages host binaries (`bookclerk`, `bookclerkd`, helpers) into artifacts.
///
/// # Arguments
///
/// * `root` - Cargo workspace root directory.
/// * `out_dir` - Filesystem path (`out_dir`).
/// * `version` - String `version` for this call.
///
/// # Returns
///
/// The successful result value for this operation.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
///
/// # Panics
///
/// Panics when an internal invariant does not hold.
pub fn package_hosts(root: &Path, out_dir: &Path, version: &str) -> Result<()> {
    ensure_ui_dist(root)?;
    build_hosts(root)?;
    let bundle = out_dir.join(bundle_dir_name(version));
    if bundle.exists() {
        fs::remove_dir_all(&bundle).with_context(|| format!("remove {}", bundle.display()))?;
    }
    fs::create_dir_all(&bundle).with_context(|| format!("create {}", bundle.display()))?;

    let bin_dir = root.join("target").join("release");
    for (_pkg, dest_name) in host_binaries(root)? {
        let src = resolve_host_binary(&bin_dir, &dest_name)?;
        let dest = bundle.join(exe_name(&dest_name));
        fs::copy(&src, &dest)
            .with_context(|| format!("copy {} -> {}", src.display(), dest.display()))?;
        set_executable(&dest)?;
        eprintln!("copied {} -> {}", src.display(), dest.display());
    }
    copy_pinned_workerd(root, &bundle)?;
    sign_programs(root, &bundle)?;
    write_license_files(root, &bundle, &Contents::platform(root, &[])?, version)?;

    let archive = archive_path(out_dir, "bookclerk", version, bookclerk_target());
    write_dir_archive(&bundle, &archive)?;
    let digest = sha256_file(&archive)?;
    let sums_path = out_dir.join(format!(
        "SHA256SUMS-bookclerk-{}-{}",
        version,
        bookclerk_target()
    ));
    fs::write(
        &sums_path,
        format!(
            "{digest}  {}\n",
            archive
                .file_name()
                .unwrap_or(archive.as_os_str())
                .to_string_lossy()
        ),
    )
    .with_context(|| format!("write {}", sums_path.display()))?;
    eprintln!("packaged hosts -> {}", archive.display());
    Ok(())
}

/// Packages platform guests (sqlite, local, embedder, media_download, metadata_files) into artifacts.
///
/// # Arguments
///
/// * `root` - Cargo workspace root directory.
/// * `out_dir` - Filesystem path (`out_dir`).
/// * `version` - String `version` for this call.
///
/// # Returns
///
/// The successful result value for this operation.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
///
/// # Panics
///
/// Panics when an internal invariant does not hold.
pub fn package_platform(root: &Path, out_dir: &Path, version: &str) -> Result<()> {
    ensure_ui_dist(root)?;
    plugins::build_selection(
        root,
        true,
        BuildSelection {
            platform: true,
            ..Default::default()
        },
    )?;
    let staged = root.join("target").join("plugin-artifacts-pack-platform");
    plugins::stage_platform_for_pack(root, &staged, true, true)?;

    let bundle = out_dir.join(bundle_dir_name(version));
    if bundle.exists() {
        fs::remove_dir_all(&bundle).with_context(|| format!("remove {}", bundle.display()))?;
    }
    fs::create_dir_all(&bundle).with_context(|| format!("create {}", bundle.display()))?;

    let bin_dir = root.join("target").join("release");
    for (_pkg, dest_name) in host_binaries(root)? {
        let src = resolve_host_binary(&bin_dir, &dest_name)?;
        let dest = bundle.join(exe_name(&dest_name));
        fs::copy(&src, &dest)
            .with_context(|| format!("copy {} -> {}", src.display(), dest.display()))?;
        set_executable(&dest)?;
    }
    copy_pinned_workerd(root, &bundle)?;
    sign_programs(root, &bundle)?;
    write_license_files(root, &bundle, &Contents::platform(root, &[])?, version)?;
    copy_dir_all(
        &root.join("ui").join("dist"),
        &bundle.join("ui").join("dist"),
    )?;

    let plugins_root = bundle.join("plugins");
    fs::create_dir_all(&plugins_root)
        .with_context(|| format!("create {}", plugins_root.display()))?;
    for guest in plugins::discover_platform(root)? {
        let leaf = plugins::guest_install_leaf(&guest)?;
        let dest = plugins_root.join(&leaf);
        copy_dir_all(&staged.join(&leaf), &dest)?;
        // Before the receipt records its digest.
        sign_programs(root, &dest)?;
        if let Some(package) = guest.package.as_deref() {
            if bookclerk_plugin_catalog::platform_artifact(package, &guest.id).is_some() {
                let text = fs::read_to_string(dest.join("plugin.toml"))
                    .with_context(|| format!("read {}", dest.join("plugin.toml").display()))?;
                let manifest = bookclerk_plugin_manifest::PluginManifest::parse(&text)
                    .with_context(|| format!("parse {}", dest.join("plugin.toml").display()))?;
                bookclerk_plugin_catalog::stamp_platform_receipt(
                    &dest,
                    bundle.as_path(),
                    package,
                    &manifest,
                    version,
                )
                .with_context(|| format!("stamp platform receipt for {}", guest.id))?;
            }
        }
        eprintln!("bundled platform plugin `{}` ({leaf})", guest.id);
    }
    check_runtime(&bundle)?;

    let archive = archive_path(out_dir, "bookclerk-platform", version, bookclerk_target());
    write_dir_archive(&bundle, &archive)?;
    let digest = sha256_file(&archive)?;
    let sums_path = out_dir.join(format!(
        "SHA256SUMS-bookclerk-platform-{}-{}",
        version,
        bookclerk_target()
    ));
    fs::write(
        &sums_path,
        format!(
            "{digest}  {}\n",
            archive
                .file_name()
                .unwrap_or(archive.as_os_str())
                .to_string_lossy()
        ),
    )
    .with_context(|| format!("write {}", sums_path.display()))?;
    eprintln!("packaged platform -> {}", archive.display());
    Ok(())
}

/// Where [`stage_desktop_runtime`] puts the desktop app's runtime, under
/// `target/`. `crates/bookclerk-desktop/tauri.packaging.json` bundles this
/// folder as the app's `runtime/` resource.
pub const DESKTOP_RUNTIME_STAGE: &str = "desktop-runtime";

/// Stages the host runtime the desktop app's packages carry.
///
/// Builds the platform bundle ([`package_platform`]: release helpers,
/// `workerd`, the platform plugins and the web app) and leaves the result in
/// `target/desktop-runtime/`, where the packaging config picks it up. The
/// bundle's install ledger and lock are dropped, as the container image
/// does: the app's files directory keeps its own. So is `bookclerkd`, since
/// the app runs the host in-process. The `bookclerk` command stays, beside
/// the helpers it needs; each package puts it on the `PATH` where it can. On
/// Windows the script that does so (`packaging/desktop/path.ps1`) goes in
/// too, with the icon Windows shows on the app's notifications
/// (`bookclerk.png`). The license files name the window's own crates as well.
///
/// # Arguments
///
/// * `root` - Cargo workspace root directory.
/// * `version` - Version stamped into the platform plugins' receipts.
///
/// # Returns
///
/// The staged runtime directory.
///
/// # Errors
///
/// Returns an error when the platform bundle, the web app or a copy fails,
/// or the staged runtime lacks a helper the desktop app needs.
pub fn stage_desktop_runtime(root: &Path, version: &str) -> Result<PathBuf> {
    let out = root.join("target").join("desktop-stage");
    package_platform(root, &out, version)?;
    let runtime = finish_runtime(
        &out.join(bundle_dir_name(version)),
        &root.join("target").join(DESKTOP_RUNTIME_STAGE),
    )?;
    let daemon = runtime.join(exe_name("bookclerkd"));
    fs::remove_file(&daemon).with_context(|| format!("remove {}", daemon.display()))?;
    // The platform bundle's notices don't know the window's crates.
    write_license_files(root, &runtime, &Contents::desktop(root)?, version)?;
    if cfg!(target_os = "windows") {
        stage_windows_files(root, &runtime)?;
    }
    eprintln!("staged desktop runtime -> {}", runtime.display());
    Ok(runtime)
}

/// Adds what only the Windows installer needs to the staged runtime: the
/// script that puts `bookclerk` on the `PATH`, and the icon it registers for
/// the app's notifications (`packaging/desktop/windows-hooks.nsh`).
///
/// # Arguments
///
/// * `root` - Cargo workspace root directory.
/// * `runtime` - The staged runtime folder.
///
/// # Errors
///
/// Returns an error naming the file that could not be copied.
fn stage_windows_files(root: &Path, runtime: &Path) -> Result<()> {
    for (source, name) in [
        ("packaging/desktop/path.ps1", "path.ps1"),
        (
            "assets/brand/png/mark/bookclerk-mark-256.png",
            "bookclerk.png",
        ),
    ] {
        let source = root.join(source);
        fs::copy(&source, runtime.join(name))
            .with_context(|| format!("copy {}", source.display()))?;
    }
    Ok(())
}

/// Turns a platform bundle into the runtime folder an installed package
/// carries.
///
/// Moves `bundle` to `runtime` (replacing an earlier one), drops the
/// bundle's own install ledger and lock, and checks the result.
///
/// # Arguments
///
/// * `bundle` - A `package-platform` bundle directory; it is moved.
/// * `runtime` - Where the runtime folder goes.
///
/// # Returns
///
/// `runtime`.
///
/// # Errors
///
/// Returns an error when a move or removal fails, or the result lacks
/// the `bookclerk` command, a helper, `plugins/`, the web app or the license
/// files.
pub(crate) fn finish_runtime(bundle: &Path, runtime: &Path) -> Result<PathBuf> {
    if runtime.exists() {
        fs::remove_dir_all(runtime).with_context(|| format!("remove {}", runtime.display()))?;
    }
    fs::rename(bundle, runtime)
        .with_context(|| format!("move {} -> {}", bundle.display(), runtime.display()))?;
    for leftover in ["install-ledger.json", ".plugin-mutation.lock"] {
        let path = runtime.join(leftover);
        if path.exists() {
            fs::remove_file(&path).with_context(|| format!("remove {}", path.display()))?;
        }
    }
    check_runtime(runtime)?;
    Ok(runtime.to_path_buf())
}

/// The desktop app's package formats on this platform, as `cargo tauri
/// build --bundles` names them: `.deb` and AppImage on Linux, an
/// NSIS installer on Windows, an app and `.dmg` on macOS.
fn desktop_bundles() -> &'static str {
    if cfg!(target_os = "windows") {
        "nsis"
    } else if cfg!(target_os = "macos") {
        "app,dmg"
    } else {
        "deb,appimage"
    }
}

/// The packaging configs `cargo tauri build` merges, in order, on this
/// platform. On macOS an overlay signs the app without a certificate, unless
/// `APPLE_SIGNING_IDENTITY` names one, and lists the 16 to 512 px icons only: every
/// icon goes into the app's `.icns`, which has no 1x slot for a 1024 px
/// image (that size only exists as 512 px @2x).
fn desktop_configs() -> &'static [&'static str] {
    if cfg!(target_os = "macos") {
        &["tauri.packaging.json", "tauri.packaging.macos.json"]
    } else {
        &["tauri.packaging.json"]
    }
}

/// The `cargo tauri build` call that bundles the desktop app with the
/// packaging configs, run in the desktop crate.
///
/// # Arguments
///
/// * `root` - Cargo workspace root directory.
///
/// # Returns
///
/// The command, not yet run.
pub fn tauri_build_command(root: &Path) -> std::process::Command {
    let signing = if cfg!(target_os = "windows") {
        windows_bundle_config()
    } else {
        None
    };
    tauri_build_command_with(root, signing)
}

/// The [`tauri_build_command`] with the signing configuration given.
///
/// # Arguments
///
/// * `root` - Cargo workspace root directory.
/// * `signing` - Tauri configuration, as JSON, that signs the app and its
///   installer; `None` leaves them unsigned.
fn tauri_build_command_with(root: &Path, signing: Option<String>) -> std::process::Command {
    let mut cmd =
        std::process::Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    cmd.current_dir(root.join("crates").join("bookclerk-desktop"))
        .args(["tauri", "build", "--features", "window"]);
    for config in desktop_configs() {
        cmd.args(["--config", config]);
    }
    if let Some(signing) = signing {
        cmd.args(["--config", &signing]);
    }
    cmd.args(["--bundles", desktop_bundles()]);
    cmd
}

/// Checks that `runtime` holds what an installed package needs from it.
///
/// # Errors
///
/// Returns an error naming the first missing command or helper, `plugins/`,
/// the web app, a license file or the bill of materials.
fn check_runtime(runtime: &Path) -> Result<()> {
    for helper in [
        "bookclerk",
        "bookclerk-jail",
        "bookclerk-workerd",
        "bookclerk-media-worker",
        "workerd",
    ] {
        let path = runtime.join(exe_name(helper));
        if !path.is_file() {
            bail!("packaged runtime is missing {}", path.display());
        }
    }
    for dir in ["plugins", "ui/dist"] {
        if !runtime.join(dir).is_dir() {
            bail!(
                "packaged runtime is missing {}/",
                runtime.join(dir).display()
            );
        }
    }
    require_license_files(runtime)
}

/// Directory name inside a platform archive (`bookclerk-{version}-{target}`).
pub(crate) fn bundle_dir_name(version: &str) -> String {
    format!("bookclerk-{}-{}", version, bookclerk_target())
}

/// Copies the pinned `workerd` binary and version stamp into the platform bundle.
fn copy_pinned_workerd(root: &Path, bundle: &Path) -> Result<()> {
    let workerd = crate::ensure_workerd_for_profile(root, true)?;
    let workerd = bookclerk_sandbox::require_spawn_executable(&workerd)
        .with_context(|| format!("validate workerd binary {}", workerd.display()))?;
    let dest_name = bookclerk_workerd::binary_name();
    let dest = bookclerk_sandbox::require_under_root(&bundle.join(dest_name), bundle)
        .with_context(|| format!("validate workerd dest under {}", bundle.display()))?;
    fs::copy(&workerd, &dest)
        .with_context(|| format!("copy {} -> {}", workerd.display(), dest.display()))?;
    set_executable(&dest)?;
    let stamp_src = workerd
        .parent()
        .map(|d| d.join(bookclerk_workerd::WORKERD_VERSION_STAMP));
    if let Some(src) = stamp_src {
        let stamp_dest = bookclerk_sandbox::require_under_root(
            &bundle.join(bookclerk_workerd::WORKERD_VERSION_STAMP),
            bundle,
        )
        .with_context(|| format!("validate workerd stamp dest under {}", bundle.display()))?;
        if src.is_file() {
            let _ = fs::copy(&src, &stamp_dest);
        }
    }
    copy_pyodide_bundle(&workerd, bundle)?;
    eprintln!("copied pinned workerd -> {}", dest.display());
    Ok(())
}

/// Copies the pinned Pyodide bundle beside `workerd` into the platform
/// bundle's own Pyodide directory, where the launcher points Python isolates.
///
/// # Errors
///
/// When the bundle is missing beside `workerd` or cannot be copied.
fn copy_pyodide_bundle(workerd: &Path, bundle: &Path) -> Result<()> {
    let src_dir = bookclerk_workerd::pyodide_bundle_dir(workerd)
        .with_context(|| format!("locate the Pyodide bundle beside {}", workerd.display()))?;
    let src = src_dir.join(bookclerk_workerd::PYODIDE_BUNDLE_FILE);
    let dest_dir = bookclerk_sandbox::require_under_root(
        &bundle.join(bookclerk_workerd::PYODIDE_BUNDLE_DIR),
        bundle,
    )
    .with_context(|| format!("validate Pyodide dest under {}", bundle.display()))?;
    fs::create_dir_all(&dest_dir).with_context(|| format!("create {}", dest_dir.display()))?;
    let dest = dest_dir.join(bookclerk_workerd::PYODIDE_BUNDLE_FILE);
    fs::copy(&src, &dest)
        .with_context(|| format!("copy {} -> {}", src.display(), dest.display()))?;
    Ok(())
}

/// Archive path using a Bookclerk target or legacy rustc triple in the filename.
///
/// New packaging prefers Bookclerk names (`linux-x64-gnu`); legacy triples are
/// still accepted so older docs/CI keep working during the transition.
fn archive_path(out_dir: &Path, crate_name: &str, version: &str, target: &str) -> PathBuf {
    let target = normalize_bookclerk_target(target).unwrap_or(target);
    let ext = if uses_zip_archive(target) {
        "zip"
    } else {
        "tar.gz"
    };
    out_dir.join(format!("{crate_name}-{version}-{target}.{ext}"))
}

/// Archives a staged plugin directory as zip on Windows and tar.gz elsewhere.
fn write_plugin_archive(plugin_dir: &Path, archive: &Path) -> Result<()> {
    write_dir_archive(plugin_dir, archive)
}

/// Writes `src_dir` as zip (Windows) or tar.gz (Unix) at `archive`.
fn write_dir_archive(src_dir: &Path, archive: &Path) -> Result<()> {
    if cfg!(target_os = "windows") {
        write_zip_dir(src_dir, archive)
    } else {
        write_tar_gz_dir(src_dir, archive)
    }
}

/// Walks `src_dir` into a gzip tar, skipping the root directory entry.
fn write_tar_gz_dir(src_dir: &Path, archive: &Path) -> Result<()> {
    let file = File::create(archive).with_context(|| format!("create {}", archive.display()))?;
    let enc = GzEncoder::new(file, Compression::default());
    let mut tar = tar::Builder::new(enc);
    for entry in WalkDir::new(src_dir) {
        let entry = entry.with_context(|| format!("walk {}", src_dir.display()))?;
        let path = entry.path();
        let rel = path.strip_prefix(src_dir).context("strip archive prefix")?;
        if rel.as_os_str().is_empty() {
            continue;
        }
        if entry.file_type().is_dir() {
            tar.append_dir(rel, path)
                .with_context(|| format!("tar dir {}", path.display()))?;
        } else if entry.file_type().is_file() {
            tar.append_path_with_name(path, rel)
                .with_context(|| format!("tar file {}", path.display()))?;
        }
    }
    tar.finish().context("finish tar archive")?;
    Ok(())
}

/// Walks files under `src_dir` into a deflated zip with POSIX-style relative paths.
fn write_zip_dir(src_dir: &Path, archive: &Path) -> Result<()> {
    let file = File::create(archive).with_context(|| format!("create {}", archive.display()))?;
    let mut zip = ZipWriter::new(BufWriter::new(file));
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for entry in WalkDir::new(src_dir) {
        let entry = entry.with_context(|| format!("walk {}", src_dir.display()))?;
        let path = entry.path();
        if !entry.file_type().is_file() {
            continue;
        }
        let rel = path
            .strip_prefix(src_dir)
            .context("strip zip prefix")?
            .to_string_lossy()
            .replace('\\', "/");
        zip.start_file(rel, options).context("zip start_file")?;
        let mut reader = File::open(path).with_context(|| format!("open {}", path.display()))?;
        std::io::copy(&mut reader, &mut zip).context("zip write")?;
    }
    zip.finish().context("finish zip")?;
    Ok(())
}

/// Hex-encoded SHA-256 of the entire file (used for SHA256SUMS sidecars).
fn sha256_file(path: &Path) -> Result<String> {
    let bytes = fs::read(path).with_context(|| format!("read {}", path.display()))?;
    Ok(hex::encode(Sha256::digest(bytes)))
}

/// Builds the platform host selection (CLI, daemon, helpers) in `root`.
fn build_hosts(root: &Path) -> Result<()> {
    plugins::build_selection(
        root,
        true,
        BuildSelection {
            platform: true,
            ..Default::default()
        },
    )
}

/// Resolves a host binary in `bin_dir`, appending `.exe` on Windows; missing files error.
fn resolve_host_binary(bin_dir: &Path, name: &str) -> Result<PathBuf> {
    let plain = bin_dir.join(exe_name(name));
    if plain.is_file() {
        return Ok(plain);
    }
    bail!("missing host binary: {}", plain.display());
}

/// Host binary filename, with `.exe` on Windows.
fn exe_name(base: &str) -> String {
    if cfg!(target_os = "windows") {
        format!("{base}.exe")
    } else {
        base.to_string()
    }
}

/// Recursively copies `src` to `dest`, marking copied files executable on Unix.
fn copy_dir_all(src: &Path, dest: &Path) -> Result<()> {
    fs::create_dir_all(dest).with_context(|| format!("create {}", dest.display()))?;
    for entry in WalkDir::new(src) {
        let entry = entry.with_context(|| format!("walk {}", src.display()))?;
        let path = entry.path();
        let rel = path.strip_prefix(src).context("strip copy prefix")?;
        if rel.as_os_str().is_empty() {
            continue;
        }
        let out = dest.join(rel);
        if entry.file_type().is_dir() {
            fs::create_dir_all(&out).with_context(|| format!("create {}", out.display()))?;
        } else if entry.file_type().is_file() {
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent)
                    .with_context(|| format!("create {}", parent.display()))?;
            }
            fs::copy(path, &out)
                .with_context(|| format!("copy {} -> {}", path.display(), out.display()))?;
            set_executable(&out)?;
        }
    }
    Ok(())
}

/// Makes a packaged host or helper binary executable (Unix mode `0o755`).
fn set_executable(path: &Path) -> Result<()> {
    set_mode(path, 0o755)
}

/// Sets a packaged file's Unix permission bits; Windows has none.
///
/// # Errors
///
/// Returns an error when the permissions can't be read or changed.
#[cfg(unix)]
pub(crate) fn set_mode(path: &Path, mode: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(path)
        .with_context(|| format!("metadata {}", path.display()))?
        .permissions();
    perms.set_mode(mode);
    fs::set_permissions(path, perms).with_context(|| format!("chmod {}", path.display()))?;
    Ok(())
}

/// Sets a packaged file's Unix permission bits; Windows has none.
#[cfg(not(unix))]
pub(crate) fn set_mode(_path: &Path, _mode: u32) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sbom::{self, SBOM_FILE};

    #[test]
    fn archive_names_prefer_bookclerk_target() {
        let path = archive_path(
            Path::new("/out"),
            "bookclerk-plugin-source-audible",
            "0.1.0",
            "linux-x64-gnu",
        );
        let name = path.file_name().unwrap().to_string_lossy();
        assert_eq!(
            name.as_ref(),
            "bookclerk-plugin-source-audible-0.1.0-linux-x64-gnu.tar.gz"
        );
    }

    #[test]
    fn archive_names_normalize_legacy_rust_triples() {
        let path = archive_path(
            Path::new("/out"),
            "bookclerk-plugin-source-audible",
            "0.1.0",
            "x86_64-unknown-linux-gnu",
        );
        let name = path.file_name().unwrap().to_string_lossy();
        assert!(name.ends_with("linux-x64-gnu.tar.gz"));

        let win = archive_path(
            Path::new("/out"),
            "bookclerk-plugin-source-audible",
            "0.1.0",
            "x86_64-pc-windows-msvc",
        );
        assert!(win
            .file_name()
            .unwrap()
            .to_string_lossy()
            .ends_with("windows-x64.zip"));
    }

    #[test]
    fn maps_host_triple_to_bookclerk_target() {
        assert_eq!(
            normalize_bookclerk_target("x86_64-unknown-linux-gnu"),
            Some("linux-x64-gnu")
        );
        assert_eq!(
            normalize_bookclerk_target("linux-x64-gnu"),
            Some("linux-x64-gnu")
        );
        assert!(uses_zip_archive("windows-x64"));
        assert!(!uses_zip_archive("linux-x64-gnu"));
    }

    #[test]
    fn a_packaged_runtime_needs_the_command_every_helper_plugins_and_the_web_app() {
        let runtime = tempfile::tempdir().unwrap();
        let root = runtime.path();
        let err = check_runtime(root).unwrap_err();
        assert!(err.to_string().contains("missing"), "{err}");
        for helper in [
            "bookclerk",
            "bookclerk-jail",
            "bookclerk-workerd",
            "bookclerk-media-worker",
            "workerd",
        ] {
            fs::write(root.join(exe_name(helper)), b"").unwrap();
        }
        let err = check_runtime(root).unwrap_err();
        assert!(err.to_string().contains("plugins"), "{err}");
        fs::create_dir_all(root.join("plugins")).unwrap();
        let err = check_runtime(root).unwrap_err();
        assert!(err.to_string().contains("ui/dist"), "{err}");
        fs::create_dir_all(root.join("ui/dist")).unwrap();
        for file in ["LICENSE", "TRADEMARK.md", "THIRD-PARTY-NOTICES.txt"] {
            let err = check_runtime(root).unwrap_err();
            assert!(err.to_string().contains(file), "{err}");
            fs::write(root.join(file), b"THIRD-PARTY NOTICES").unwrap();
        }
        let err = check_runtime(root).unwrap_err();
        assert!(err.to_string().contains(SBOM_FILE), "{err}");
        fs::write(
            root.join(SBOM_FILE),
            sbom::render("bookclerk", &[], "1.0.0").unwrap(),
        )
        .unwrap();
        check_runtime(root).unwrap();
    }

    #[test]
    fn a_platform_bundle_becomes_a_packaged_runtime() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = dir.path().join("bundle");
        let runtime = dir.path().join("desktop-runtime");
        fs::create_dir_all(bundle.join("plugins")).unwrap();
        for file in [
            exe_name("bookclerk-jail"),
            exe_name("bookclerk-workerd"),
            exe_name("bookclerk-media-worker"),
            exe_name("workerd"),
            exe_name("bookclerk"),
            exe_name("bookclerkd"),
            "install-ledger.json".to_owned(),
        ] {
            fs::write(bundle.join(file), b"").unwrap();
        }
        for file in ["LICENSE", "TRADEMARK.md", "THIRD-PARTY-NOTICES.txt"] {
            fs::write(bundle.join(file), b"THIRD-PARTY NOTICES").unwrap();
        }
        fs::write(
            bundle.join(SBOM_FILE),
            sbom::render("bookclerk", &[], "1.0.0").unwrap(),
        )
        .unwrap();
        let ui = bundle.join("ui/dist");
        fs::create_dir_all(&ui).unwrap();
        fs::write(ui.join("index.html"), b"<!doctype html>").unwrap();
        // An earlier runtime is replaced.
        fs::create_dir_all(runtime.join("stale")).unwrap();

        let staged = finish_runtime(&bundle, &runtime).unwrap();
        assert_eq!(staged, runtime);
        assert!(!bundle.exists());
        assert!(!runtime.join("stale").exists());
        assert!(runtime.join("ui").join("dist").join("index.html").is_file());
        assert!(runtime.join(exe_name("bookclerk-jail")).is_file());
        assert!(runtime.join(exe_name("bookclerk")).is_file());
        assert!(!runtime.join("install-ledger.json").exists());
    }

    #[test]
    fn a_bundle_missing_a_helper_is_not_a_packaged_runtime() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = dir.path().join("bundle");
        fs::create_dir_all(bundle.join("plugins")).unwrap();
        let err = finish_runtime(&bundle, &dir.path().join("runtime")).unwrap_err();
        assert!(err.to_string().contains("missing"), "{err}");
    }

    #[test]
    fn the_desktop_crate_inherits_tauri_so_linux_packages_need_no_appindicator() {
        // The Tauri CLI collects the features of every `tauri` entry that
        // isn't inherited, and answers `tray-icon`, which only Windows and
        // macOS turn on, by failing without libappindicator on Linux.
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("bookclerk-desktop")
            .join("Cargo.toml");
        let manifest: toml::Table = fs::read_to_string(manifest).unwrap().parse().unwrap();
        let mut tables = vec![&manifest["dependencies"]];
        for target in manifest["target"].as_table().unwrap().values() {
            tables.extend(target.get("dependencies"));
        }
        let entries: Vec<_> = tables.iter().filter_map(|t| t.get("tauri")).collect();
        assert_eq!(entries.len(), 2);
        for entry in entries {
            assert_eq!(entry["workspace"].as_bool(), Some(true), "{entry}");
        }
    }

    #[test]
    fn the_windows_runtime_has_every_file_the_installer_hooks_name() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
        let runtime = tempfile::tempdir().unwrap();
        stage_windows_files(&root, runtime.path()).unwrap();
        let hooks = fs::read_to_string(root.join("packaging/desktop/windows-hooks.nsh")).unwrap();
        let named: Vec<&str> = hooks
            .split(r"$INSTDIR\runtime\")
            .skip(1)
            .filter_map(|rest| rest.split('"').next())
            .collect();
        assert_eq!(named, ["path.ps1", "bookclerk.png"]);
        for name in named {
            assert!(fs::metadata(runtime.path().join(name)).unwrap().len() > 0);
        }

        let missing = stage_windows_files(runtime.path(), runtime.path()).unwrap_err();
        assert!(missing.to_string().contains("path.ps1"), "{missing}");
    }

    #[test]
    fn tauri_bundles_the_desktop_crate_with_the_packaging_config() {
        let root = Path::new("/workspace");
        for signing in [None, Some("{\"bundle\":{}}".to_owned())] {
            let cmd = tauri_build_command_with(root, signing.clone());
            assert_eq!(
                cmd.get_current_dir(),
                Some(root.join("crates").join("bookclerk-desktop").as_path())
            );
            let args: Vec<String> = cmd
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect();
            let mut want: Vec<String> = ["tauri", "build", "--features", "window"]
                .map(String::from)
                .to_vec();
            for config in desktop_configs() {
                want.extend(["--config".to_owned(), (*config).to_owned()]);
            }
            // After the packaging configs, so that it wins.
            want.extend(signing.into_iter().flat_map(|s| ["--config".to_owned(), s]));
            want.extend(["--bundles".to_owned(), desktop_bundles().to_owned()]);
            assert_eq!(args, want);
        }
        assert_eq!(desktop_configs()[0], "tauri.packaging.json");
    }
}
