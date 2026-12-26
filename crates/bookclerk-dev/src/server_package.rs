//! The server's Debian package (`cargo package-server`): the platform bundle
//! as a systemd service, for a computer without a screen.

use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};
use walkdir::WalkDir;

use crate::package::{self, bundle_dir_name, finish_runtime, set_mode};

/// The package's name; `crates/bookclerk-desktop/tauri.packaging.json` lists
/// it as a conflict of the desktop app's package, since both install
/// `/usr/bin/bookclerk`.
const PACKAGE: &str = "bookclerk-server";

/// The desktop app's package, as Tauri names it after its product name.
const DESKTOP_PACKAGE: &str = "bookclerk";

/// Where the package puts the platform bundle. The unit
/// (`packaging/systemd/bookclerkd.service`) and the `bookclerk` command
/// (`packaging/server/bookclerk.sh`) name the same folder.
const INSTALL_DIR: &str = "usr/lib/bookclerk";

/// Packages the server as a Debian package.
///
/// Builds the platform bundle ([`package::package_platform`]: the hosts, the
/// helpers, `workerd`, the platform plugins and the web app), adds the
/// systemd unit, the `bookclerk` command and the maintainer scripts from
/// `packaging/server/`, and runs `dpkg-deb`. The package needs no webview,
/// so it installs on a computer without a screen.
///
/// # Arguments
///
/// * `root` - Cargo workspace root directory.
/// * `version` - Version of the package and the platform plugins' receipts.
///
/// # Returns
///
/// The package, under `target/release/bundle/server/`.
///
/// # Errors
///
/// Returns an error on another platform than 64-bit Linux, or when the
/// platform build, a copy, `dpkg-shlibdeps` or `dpkg-deb` fails.
pub fn package_server(root: &Path, version: &str) -> Result<PathBuf> {
    let arch = debian_arch(package::bookclerk_target())?;
    let out = root.join("target").join("server-stage");
    package::package_platform(root, &out, version)?;

    let packages = root
        .join("target")
        .join("release")
        .join("bundle")
        .join("server");
    let bundle = out.join(bundle_dir_name(version));
    let package = build_package(root, &bundle, &out, &packages, version, arch)?;
    eprintln!("server package -> {}", package.display());
    Ok(package)
}

/// Builds the Debian package from a finished platform bundle.
///
/// # Arguments
///
/// * `root` - Cargo workspace root, for the files under `packaging/`.
/// * `bundle` - The platform bundle; it is moved into the package's tree.
/// * `work` - Folder for the package's tree; an earlier tree is replaced.
/// * `packages` - Folder the package goes to.
/// * `version` - Bookclerk's version, not yet in Debian's form.
/// * `arch` - Debian's name of the architecture.
///
/// # Returns
///
/// The package's path in `packages`.
///
/// # Errors
///
/// Returns an error when the bundle is incomplete, or a copy,
/// `dpkg-shlibdeps` or `dpkg-deb` fails.
fn build_package(
    root: &Path,
    bundle: &Path,
    work: &Path,
    packages: &Path,
    version: &str,
    arch: &str,
) -> Result<PathBuf> {
    let tree = work.join("deb");
    if tree.exists() {
        fs::remove_dir_all(&tree).with_context(|| format!("remove {}", tree.display()))?;
    }
    let install = tree.join(INSTALL_DIR);
    create_parent(&install)?;
    finish_runtime(bundle, &install)?;
    add_package_files(root, &tree)?;

    let depends = shared_library_depends(work, &install)?;
    let control = control_file(version, arch, installed_kib(&tree)?, &depends);
    write_control_files(root, &tree, &control)?;

    fs::create_dir_all(packages).with_context(|| format!("create {}", packages.display()))?;
    let package = packages.join(format!("{PACKAGE}_{}_{arch}.deb", debian_version(version)));
    run(Command::new("dpkg-deb")
        .args(["--root-owner-group", "--build"])
        .arg(&tree)
        .arg(&package))?;
    Ok(package)
}

/// The files the package installs outside the bundle: `(source in the
/// repository, path in the package, Unix mode)`.
const PACKAGE_FILES: [(&str, &str, u32); 4] = [
    ("packaging/server/bookclerk.sh", "usr/bin/bookclerk", 0o755),
    (
        "packaging/systemd/bookclerkd.service",
        "usr/lib/systemd/system/bookclerkd.service",
        0o644,
    ),
    (
        "packaging/server/copyright",
        "usr/share/doc/bookclerk-server/copyright",
        0o644,
    ),
    (
        "config/config.example.toml",
        "usr/share/doc/bookclerk-server/config.example.toml",
        0o644,
    ),
];

/// Copies [`PACKAGE_FILES`] into the package's `tree`.
///
/// # Errors
///
/// Returns an error when a file is missing or can't be copied.
fn add_package_files(root: &Path, tree: &Path) -> Result<()> {
    for (source, dest, mode) in PACKAGE_FILES {
        install_file(&root.join(source), &tree.join(dest), mode)?;
    }
    Ok(())
}

/// Writes `DEBIAN/control` and the maintainer scripts into the package's
/// `tree`.
///
/// # Errors
///
/// Returns an error when a file can't be read or written.
fn write_control_files(root: &Path, tree: &Path, control: &str) -> Result<()> {
    let debian = tree.join("DEBIAN");
    fs::create_dir_all(&debian).with_context(|| format!("create {}", debian.display()))?;
    let path = debian.join("control");
    fs::write(&path, control).with_context(|| format!("write {}", path.display()))?;
    set_mode(&path, 0o644)?;
    for script in ["postinst", "prerm", "postrm"] {
        let source = root.join("packaging").join("server").join(script);
        install_file(&source, &debian.join(script), 0o755)?;
    }
    Ok(())
}

/// Copies `source` to `dest` with `mode`, creating the folder above it.
///
/// # Errors
///
/// Returns an error when the copy fails.
fn install_file(source: &Path, dest: &Path, mode: u32) -> Result<()> {
    create_parent(dest)?;
    fs::copy(source, dest)
        .with_context(|| format!("copy {} -> {}", source.display(), dest.display()))?;
    set_mode(dest, mode)
}

/// Creates the folder above `path`.
///
/// # Errors
///
/// Returns an error when it can't be created.
fn create_parent(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    Ok(())
}

/// The package's `DEBIAN/control`.
///
/// # Arguments
///
/// * `version` - Bookclerk's version, not yet in Debian's form.
/// * `arch` - Debian's name of the architecture.
/// * `installed_kib` - Size of the installed files, in KiB.
/// * `shared_libraries` - The packages the binaries' shared libraries come
///   from, as `dpkg-shlibdeps` lists them.
fn control_file(version: &str, arch: &str, installed_kib: u64, shared_libraries: &str) -> String {
    let version = debian_version(version);
    let separator = if shared_libraries.is_empty() {
        ""
    } else {
        ", "
    };
    format!(
        "Package: {PACKAGE}\n\
         Version: {version}\n\
         Architecture: {arch}\n\
         Maintainer: Bookclerk <contact@bookclerk.app>\n\
         Installed-Size: {installed_kib}\n\
         Depends: adduser, ca-certificates, init-system-helpers{separator}{shared_libraries}\n\
         Conflicts: {DESKTOP_PACKAGE}\n\
         Section: sound\n\
         Priority: optional\n\
         Homepage: https://bookclerk.app\n\
         Description: Your audiobook library, as a server\n \
         Bookclerk keeps your audiobook purchases from every store in one library.\n \
         .\n \
         This package runs it as a service and needs no screen. A computer with a\n \
         desktop wants the desktop app's package, bookclerk, instead.\n"
    )
}

/// Bookclerk's version in Debian's form: `~` before a prerelease, which sorts
/// it before the release it leads to.
fn debian_version(version: &str) -> String {
    version.replacen('-', "~", 1)
}

/// Debian's name of a Bookclerk target's architecture.
///
/// # Errors
///
/// Returns an error for a target other than 64-bit Linux.
fn debian_arch(target: &str) -> Result<&'static str> {
    match target {
        "linux-x64-gnu" => Ok("amd64"),
        "linux-arm64-gnu" => Ok("arm64"),
        other => bail!("the server package is for 64-bit Linux, not {other}"),
    }
}

/// The packages `install`'s binaries take their shared libraries from, with
/// the versions they were linked against, as `dpkg-shlibdeps` reads them from
/// this computer. A package built here therefore installs on this system's
/// release or a newer one.
///
/// # Arguments
///
/// * `work` - Folder for the source-package stub `dpkg-shlibdeps` insists on.
/// * `install` - The bundle to read, in the package's tree.
///
/// # Errors
///
/// Returns an error when `dpkg-shlibdeps` (Debian's `dpkg-dev`) fails, such
/// as for a library no installed package provides.
fn shared_library_depends(work: &Path, install: &Path) -> Result<String> {
    let stub = work.join("shlibdeps");
    let debian = stub.join("debian");
    fs::create_dir_all(&debian).with_context(|| format!("create {}", debian.display()))?;
    fs::write(
        debian.join("control"),
        format!("Source: {PACKAGE}\n\nPackage: {PACKAGE}\nArchitecture: any\n"),
    )
    .with_context(|| format!("write {}/control", debian.display()))?;
    let mut cmd = Command::new("dpkg-shlibdeps");
    cmd.current_dir(&stub).arg("-O");
    for binary in elf_files(install)? {
        cmd.arg("-e").arg(binary);
    }
    let printed = run(&mut cmd)?;
    Ok(parse_shlibs(&printed))
}

/// The package list in what `dpkg-shlibdeps -O` prints
/// (`shlibs:Depends=<list>`); empty when it lists none.
fn parse_shlibs(printed: &str) -> String {
    printed
        .lines()
        .find_map(|line| line.strip_prefix("shlibs:Depends="))
        .unwrap_or_default()
        .trim()
        .to_owned()
}

/// The ELF executables and shared libraries under `dir`.
///
/// # Errors
///
/// Returns an error when a file can't be read.
fn elf_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in WalkDir::new(dir).sort_by_file_name() {
        let entry = entry.with_context(|| format!("walk {}", dir.display()))?;
        if !entry.file_type().is_file() {
            continue;
        }
        let mut magic = Vec::new();
        fs::File::open(entry.path())
            .and_then(|file| file.take(4).read_to_end(&mut magic))
            .with_context(|| format!("read {}", entry.path().display()))?;
        if magic == b"\x7fELF" {
            found.push(entry.into_path());
        }
    }
    Ok(found)
}

/// The total size of the files under `tree`, in KiB, each rounded up.
///
/// # Errors
///
/// Returns an error when a file can't be read.
fn installed_kib(tree: &Path) -> Result<u64> {
    let mut kib = 0;
    for entry in WalkDir::new(tree) {
        let entry = entry.with_context(|| format!("walk {}", tree.display()))?;
        if entry.file_type().is_file() {
            let meta = entry
                .metadata()
                .with_context(|| format!("metadata {}", entry.path().display()))?;
            kib += meta.len().div_ceil(1024);
        }
    }
    Ok(kib)
}

/// Runs `cmd` and returns what it printed; its errors go to the terminal.
///
/// # Errors
///
/// Returns an error when the program can't be started or fails.
fn run(cmd: &mut Command) -> Result<String> {
    let program = cmd.get_program().to_string_lossy().into_owned();
    let output = cmd
        .stderr(std::process::Stdio::inherit())
        .output()
        .with_context(|| format!("run {program} (Debian and Ubuntu: `apt install dpkg-dev`)"))?;
    if !output.status.success() {
        bail!("{program} failed ({})", output.status);
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The workspace this crate is built in.
    fn workspace() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    #[test]
    fn a_prerelease_sorts_before_its_release() {
        assert_eq!(debian_version("1.2.3"), "1.2.3");
        assert_eq!(debian_version("1.2.3-rc.1"), "1.2.3~rc.1");
    }

    #[test]
    fn only_64_bit_linux_has_a_server_package() {
        assert_eq!(debian_arch("linux-x64-gnu").unwrap(), "amd64");
        assert_eq!(debian_arch("linux-arm64-gnu").unwrap(), "arm64");
        for other in ["macos-arm64", "windows-x64", "unknown"] {
            assert!(debian_arch(other).is_err(), "{other}");
        }
    }

    #[test]
    fn the_control_file_names_the_libraries_and_the_desktop_conflict() {
        let control = control_file("0.1.0-rc.1", "amd64", 42, "libc6 (>= 2.39), libstdc++6");
        for line in [
            "Package: bookclerk-server",
            "Version: 0.1.0~rc.1",
            "Architecture: amd64",
            "Installed-Size: 42",
            "Depends: adduser, ca-certificates, init-system-helpers, libc6 (>= 2.39), libstdc++6",
            "Conflicts: bookclerk",
            " .",
        ] {
            assert!(control.lines().any(|l| l == line), "{line} in\n{control}");
        }
        assert!(control.ends_with('\n'));
        // No trailing comma without libraries.
        assert!(control_file("1.0.0", "arm64", 1, "").contains("init-system-helpers\n"));
    }

    #[test]
    fn the_library_list_is_read_from_shlibdeps() {
        assert_eq!(
            parse_shlibs("shlibs:Depends=libc6 (>= 2.39), libgcc-s1 (>= 4.2)\n"),
            "libc6 (>= 2.39), libgcc-s1 (>= 4.2)"
        );
        assert_eq!(parse_shlibs(""), "");
    }

    #[test]
    fn only_elf_files_are_read_for_libraries() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("plugins")).unwrap();
        fs::write(dir.path().join("plugins/guest"), b"\x7fELF\x02").unwrap();
        fs::write(dir.path().join("plugin.toml"), b"id = 1").unwrap();
        fs::write(dir.path().join("empty"), b"").unwrap();
        assert_eq!(
            elf_files(dir.path()).unwrap(),
            vec![dir.path().join("plugins/guest")]
        );
    }

    #[test]
    fn the_unit_and_the_command_run_what_the_package_installs() {
        let root = workspace();
        let unit = fs::read_to_string(root.join("packaging/systemd/bookclerkd.service")).unwrap();
        assert!(unit.contains(&format!("ExecStart=/{INSTALL_DIR}/bookclerkd\n")));
        let command = fs::read_to_string(root.join("packaging/server/bookclerk.sh")).unwrap();
        assert!(command.contains(&format!("program=/{INSTALL_DIR}/bookclerk\n")));
        assert!(unit.contains("Environment=BOOKCLERK_FILES_DIR=/var/lib/bookclerk\n"));
        assert!(command.contains("\nlibrary=/var/lib/bookclerk\n"));
    }

    #[test]
    fn both_packages_with_a_bookclerk_command_exclude_each_other() {
        let config =
            fs::read_to_string(workspace().join("crates/bookclerk-desktop/tauri.packaging.json"))
                .unwrap();
        let config: serde_json::Value = serde_json::from_str(&config).unwrap();
        let deb = &config["bundle"]["linux"]["deb"];
        assert_eq!(deb["conflicts"], serde_json::json!([PACKAGE]));
        assert!(deb["files"]["/usr/bin/bookclerk"].is_string());
    }

    #[test]
    fn the_package_tree_gets_its_files_and_scripts() {
        let dir = tempfile::tempdir().unwrap();
        add_package_files(&workspace(), dir.path()).unwrap();
        write_control_files(&workspace(), dir.path(), "Package: x\n").unwrap();
        for (_, dest, _) in PACKAGE_FILES {
            assert!(dir.path().join(dest).is_file(), "{dest}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = |path: &str| {
                let meta = fs::metadata(dir.path().join(path)).unwrap();
                meta.permissions().mode() & 0o777
            };
            assert_eq!(mode("usr/bin/bookclerk"), 0o755);
            assert_eq!(mode("DEBIAN/postinst"), 0o755);
            assert_eq!(mode("DEBIAN/control"), 0o644);
        }
    }

    #[test]
    fn a_failing_or_missing_program_is_an_error() {
        let err = run(&mut Command::new("bookclerk-no-such-program")).unwrap_err();
        assert!(err.to_string().contains("bookclerk-no-such-program"));
        let err = run(Command::new("cargo").arg("no-such-subcommand")).unwrap_err();
        assert!(err.to_string().contains("failed"), "{err}");
    }

    /// Builds a package from a stand-in bundle whose `bookclerkd` is this
    /// test's own binary, and reads it back. Only Debian's tools can do
    /// either, so other systems have nothing to check.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_bundle_becomes_an_installable_package() {
        let has = |tool: &str| Command::new(tool).arg("--version").output().is_ok();
        if !has("dpkg-deb") || !has("dpkg-shlibdeps") {
            eprintln!("skipped: needs dpkg-dev");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let bundle = dir.path().join("bundle");
        fs::create_dir_all(bundle.join("plugins")).unwrap();
        for helper in [
            "bookclerk",
            "bookclerk-jail",
            "bookclerk-workerd",
            "bookclerk-media-worker",
            "workerd",
        ] {
            fs::write(bundle.join(helper), b"#!/bin/sh\n").unwrap();
        }
        for file in ["LICENSE", "TRADEMARK.md", "THIRD-PARTY-NOTICES.txt"] {
            fs::write(bundle.join(file), b"THIRD-PARTY NOTICES").unwrap();
        }
        fs::copy(std::env::current_exe().unwrap(), bundle.join("bookclerkd")).unwrap();
        fs::write(
            bundle.join(crate::sbom::SBOM_FILE),
            crate::sbom::render("bookclerk", &[], "0.1.0").unwrap(),
        )
        .unwrap();
        let ui = bundle.join("ui/dist");
        fs::create_dir_all(&ui).unwrap();
        fs::write(ui.join("index.html"), b"<!doctype html>").unwrap();
        let work = dir.path().join("work");
        // An earlier tree is replaced.
        fs::create_dir_all(work.join("deb/stale")).unwrap();

        let arch = debian_arch(package::bookclerk_target()).unwrap();
        let packages = dir.path().join("packages");
        let version = "0.1.0-rc.1";
        let built = build_package(&workspace(), &bundle, &work, &packages, version, arch).unwrap();

        assert_eq!(
            built,
            packages.join(format!("bookclerk-server_0.1.0~rc.1_{arch}.deb"))
        );
        let depends = run(Command::new("dpkg-deb")
            .arg("--field")
            .arg(&built)
            .arg("Depends"))
        .unwrap();
        assert!(depends.contains("libc6"), "{depends}");
        let listed = run(Command::new("dpkg-deb").arg("--contents").arg(&built)).unwrap();
        for path in [
            "./usr/bin/bookclerk",
            "./usr/lib/bookclerk/bookclerkd",
            "./usr/lib/bookclerk/THIRD-PARTY-NOTICES.txt",
            "./usr/lib/bookclerk/SBOM.cdx.json",
            "./usr/lib/bookclerk/ui/dist/index.html",
            "./usr/lib/systemd/system/bookclerkd.service",
        ] {
            assert!(
                listed.lines().any(|line| line.ends_with(path)),
                "{path} in\n{listed}"
            );
        }
        assert!(!listed.contains("stale"), "{listed}");
    }
}
