//! [`cargo` alias dispatcher](../README.md) for the external-plugin dev workflow.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use anyhow::{bail, Context, Result};
use bookclerk_dev::{
    default_artifacts, default_files_dir, ensure_ui_dist, ensure_workerd_for_profile, notices,
    package, plugins, reset_files_dir, server_package, workspace_root, workspace_version,
};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "bookclerk-dev",
    about = "Bookclerk dev workflow (cargo alias target)"
)]
/// Top-level clap parser for `cargo` aliases (`dev`, `build-app`, `reset`, …).
struct Cli {
    /// Use release profile for builds and host binaries.
    #[arg(long, global = true)]
    release: bool,
    #[command(subcommand)]
    /// Subcommand to run (build, stage, package, reset, or exec a host).
    command: Commands,
}

#[derive(Subcommand)]
/// Dev-workflow subcommands dispatched by the `cargo` aliases.
enum Commands {
    /// Build installer / guest packages selected by directory tier or guest id.
    ///
    /// At least one of `--platform`, `--optional`, `--examples`, `--plugin` is required.
    BuildApp {
        /// `default-members` + guests under `plugins/platform/`.
        #[arg(long)]
        platform: bool,
        /// Guests under `plugins/optional/`.
        #[arg(long)]
        optional: bool,
        /// Guests under `examples/`.
        #[arg(long, env = "BOOKCLERK_DEV_EXAMPLES")]
        examples: bool,
        /// Individual guest by `plugin.toml` id (repeatable, any tier).
        #[arg(long = "plugin", value_name = "ID")]
        plugins: Vec<String>,
        /// Print resolved Cargo package names (one per line) and exit.
        #[arg(long)]
        print: bool,
    },
    /// Stage **optional** and/or **example** guests to `target/plugin-artifacts`.
    ///
    /// Platform guests are installed into `$BOOKCLERK_FILES_DIR/plugins/` instead
    /// (see `cargo dev` / `install-platform`).
    StagePlugins {
        #[arg(long, env = "BOOKCLERK_PLUGIN_ARTIFACTS")]
        /// Staging directory for optional/example guests (default: `target/plugin-artifacts`).
        dest: Option<PathBuf>,
        #[arg(long)]
        /// When set, stage guests under `plugins/optional/`.
        optional: bool,
        #[arg(long, env = "BOOKCLERK_DEV_EXAMPLES")]
        /// When set, also include reference guests under `examples/`.
        examples: bool,
        #[arg(long = "plugin", value_name = "ID")]
        /// Individual optional/example guest by `plugin.toml` id (repeatable).
        plugins: Vec<String>,
        #[arg(long)]
        /// Skip Cargo build and only install/stage already-built artifacts.
        skip_build: bool,
    },
    /// Install platform guests into `$BOOKCLERK_FILES_DIR/plugins/`.
    InstallPlatform {
        #[arg(long)]
        /// Skip Cargo build and only install/stage already-built artifacts.
        skip_build: bool,
    },
    /// Full platform build (`default-members` + platform guests), install, run bookclerkd.
    ///
    /// Pass `--optional` / `--examples` to also build and stage those tiers.
    Dev {
        /// Also build and stage optional guests under `plugins/optional/`.
        #[arg(long)]
        optional: bool,
        #[arg(long, env = "BOOKCLERK_DEV_EXAMPLES")]
        /// When set, also include reference guests under `examples/`.
        examples: bool,
        #[arg(long)]
        /// Skip Cargo build and only install/stage already-built artifacts.
        skip_build: bool,
        #[arg(last = true, allow_hyphen_values = true)]
        /// Extra argv forwarded to the host binary after install/stage.
        args: Vec<String>,
    },
    /// Deprecated alias for [`Commands::Dev`].
    DevDaemon {
        #[arg(long)]
        /// Also build and stage optional guests under `plugins/optional/`.
        optional: bool,
        #[arg(long, env = "BOOKCLERK_DEV_EXAMPLES")]
        /// When set, also include reference guests under `examples/`.
        examples: bool,
        #[arg(long)]
        /// Skip Cargo build and only install/stage already-built artifacts.
        skip_build: bool,
        #[arg(last = true, allow_hyphen_values = true)]
        /// Extra argv forwarded to the host binary after install/stage.
        args: Vec<String>,
    },
    /// Same as `dev` but runs the CLI binary (same full platform build).
    DevCli {
        #[arg(long)]
        /// Also build and stage optional guests under `plugins/optional/`.
        optional: bool,
        #[arg(long, env = "BOOKCLERK_DEV_EXAMPLES")]
        /// When set, also include reference guests under `examples/`.
        examples: bool,
        #[arg(long)]
        /// Skip Cargo build and only install/stage already-built artifacts.
        skip_build: bool,
        #[arg(last = true, allow_hyphen_values = true)]
        /// Extra argv forwarded to the host binary after install/stage.
        args: Vec<String>,
    },
    /// Stage optional + examples, then run the staged conformance integration test.
    TestStaged {
        #[arg(long)]
        /// Skip Cargo build and only install/stage already-built artifacts.
        skip_build: bool,
        #[arg(long = "plugin", value_name = "ID")]
        /// Stage and check only these optional/example guests (plus platform).
        plugins: Vec<String>,
    },
    /// Build release **optional** plugins and write per-crate archives.
    PackagePlugins {
        #[arg(long)]
        /// Output directory for per-crate plugin archives (default: `target/dist/plugins`).
        out: Option<PathBuf>,
        #[arg(long)]
        /// Version stamped into archive names (default: workspace version).
        version: Option<String>,
    },
    /// Build release host binaries (+ jail, media-worker, workerd) archive.
    PackageHosts {
        #[arg(long)]
        /// Output directory for the host archive (default: `target/dist`).
        out: Option<PathBuf>,
        #[arg(long)]
        /// Version stamped into the archive name (default: workspace version).
        version: Option<String>,
    },
    /// Build hosts + platform guests (`sqlite`, `local`, `embedder`, `media_download`, `metadata_files`) installer archive.
    PackagePlatform {
        #[arg(long)]
        /// Output directory for the platform installer archive (default: `target/dist`).
        out: Option<PathBuf>,
        #[arg(long)]
        /// Version stamped into the archive name (default: workspace version).
        version: Option<String>,
    },
    /// Build the desktop app's unsigned packages for this platform.
    ///
    /// Stages the host runtime (platform bundle plus web app) in
    /// `target/desktop-runtime/`, then runs the Tauri CLI (`cargo tauri`,
    /// installed separately) with `crates/bookclerk-desktop/tauri.packaging.json`.
    /// Packages land under `target/release/bundle/`.
    PackageDesktop {
        #[arg(long)]
        /// Version stamped into the platform plugins (default: workspace version).
        version: Option<String>,
    },
    /// Build the server's Debian package: the platform bundle as a systemd
    /// service, for a Linux computer without a screen.
    ///
    /// Needs `dpkg-dev`. The package lands under `target/release/bundle/server/`.
    PackageServer {
        #[arg(long)]
        /// Version of the package and the platform plugins (default: workspace version).
        version: Option<String>,
    },
    /// Write a package's license files: `LICENSE`, `TRADEMARK.md` and the
    /// generated `THIRD-PARTY-NOTICES.txt`.
    ///
    /// The other `package-*` commands do this themselves. Needs `ui/dist`.
    PackageNotices {
        #[arg(long, required_unless_present = "check")]
        /// Folder to write them to.
        out: Option<PathBuf>,
        #[arg(long = "package", short = 'p', value_name = "CARGO_PACKAGE")]
        /// Cargo package the bundle carries besides the platform (repeatable).
        packages: Vec<String>,
        #[arg(long)]
        /// Version named in the notices (default: workspace version).
        version: Option<String>,
        #[arg(long, conflicts_with_all = ["out", "packages", "version"])]
        /// Write nothing: check that everything in every shipped package, on
        /// every shipped target, has a license text.
        check: bool,
    },
    /// Download/update the pinned Cloudflare `workerd` binary into `target/<profile>/`.
    EnsureWorkerd,
    /// Download the pinned ONNX Runtime shared library into
    /// `target/onnxruntime-<version>/` (the model plugin loads it; staging
    /// copies it beside the plugin).
    EnsureOnnxruntime,
    /// Wipe local app data under `$BOOKCLERK_FILES_DIR` (DB, config, keys, plugins).
    ///
    /// Does **not** remove Cargo `target/` or `.cargo-home/` (use `cargo clean` /
    /// delete `.cargo-home` for those). Requires `--yes`.
    Reset {
        /// When set, allows `cargo reset` to delete `BookclerkFiles/` without a prompt.
        #[arg(long)]
        yes: bool,
        /// Also remove `target/plugin-artifacts`.
        #[arg(long)]
        artifacts: bool,
        /// Override files dir (default: env or `<workspace>/BookclerkFiles`).
        #[arg(long, env = "BOOKCLERK_FILES_DIR")]
        files_dir: Option<PathBuf>,
    },
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("bookclerk-dev: {err:#}");
            ExitCode::FAILURE
        }
    }
}

/// Parses argv and dispatches the selected cargo-alias workflow.
fn run() -> Result<()> {
    let cli = Cli::parse();
    let root = workspace_root()?;
    match cli.command {
        Commands::BuildApp {
            platform,
            optional,
            examples,
            plugins: plugin_ids,
            print,
        } => {
            if !platform && !optional && !examples && plugin_ids.is_empty() {
                bail!(
                    "build-app requires --platform, --optional, --examples, and/or --plugin <id>"
                );
            }
            let sel = plugins::BuildSelection {
                platform,
                optional,
                examples,
            };
            let mut pkgs = plugins::packages_for(&root, sel)?;
            let selected = plugins::guests_by_id(&root, &plugin_ids)?;
            for pkg in plugins::packages_for_guests(&selected) {
                if !pkgs.contains(&pkg) {
                    pkgs.push(pkg);
                }
            }
            if print {
                for pkg in &pkgs {
                    println!("{pkg}");
                }
                return Ok(());
            }
            if pkgs.is_empty() {
                // Workerd-only guest ids ship `modules/`; nothing to compile.
                eprintln!("build-app: selection has no Cargo packages to build");
            } else {
                plugins::build_packages(&root, cli.release, &pkgs)?;
            }
            if platform {
                ensure_ui_dist(&root)?;
                let bin = ensure_workerd_for_profile(&root, cli.release)?;
                eprintln!("workerd ready: {}", bin.display());
            }
            Ok(())
        }
        Commands::StagePlugins {
            dest,
            optional,
            examples,
            plugins: plugin_ids,
            skip_build,
        } => {
            let artifacts = dest.unwrap_or_else(|| default_artifacts(&root));
            plugins::stage_plugins(
                &root,
                &artifacts,
                cli.release,
                optional,
                examples,
                &plugin_ids,
                skip_build,
            )
        }
        Commands::InstallPlatform { skip_build } => {
            if !skip_build {
                plugins::build_selection(
                    &root,
                    cli.release,
                    plugins::BuildSelection {
                        platform: true,
                        ..Default::default()
                    },
                )?;
            }
            let _ = ensure_workerd_for_profile(&root, cli.release)?;
            plugins::install_platform(&root, &default_files_dir(), cli.release)
        }
        Commands::EnsureWorkerd => {
            let bin = ensure_workerd_for_profile(&root, cli.release)?;
            println!("{}", bin.display());
            Ok(())
        }
        Commands::EnsureOnnxruntime => {
            match bookclerk_onnxruntime::ensure_in_target(&root.join("target"))? {
                Some(library) => println!("{}", library.display()),
                None => eprintln!("no ONNX Runtime release for this platform"),
            }
            Ok(())
        }
        Commands::Dev {
            optional,
            examples,
            skip_build,
            args,
        } => dev_host(
            &root,
            cli.release,
            Host::Daemon,
            &args,
            optional,
            examples,
            skip_build,
        ),
        Commands::DevDaemon {
            optional,
            examples,
            skip_build,
            args,
        } => {
            eprintln!("bookclerk-dev: `dev-daemon` is deprecated; use `cargo dev` (same behavior)");
            dev_host(
                &root,
                cli.release,
                Host::Daemon,
                &args,
                optional,
                examples,
                skip_build,
            )
        }
        Commands::DevCli {
            optional,
            examples,
            skip_build,
            args,
        } => dev_host(
            &root,
            cli.release,
            Host::Cli,
            &args,
            optional,
            examples,
            skip_build,
        ),
        Commands::TestStaged {
            skip_build,
            plugins: plugin_ids,
        } => test_staged(&root, cli.release, skip_build, &plugin_ids),
        Commands::PackagePlugins { out, version } => {
            let out = out.unwrap_or_else(|| root.join("target").join("dist").join("plugins"));
            package::package_plugins(
                &root,
                &out,
                version.as_deref().unwrap_or(workspace_version()),
            )
        }
        Commands::PackageHosts { out, version } => {
            let out = out.unwrap_or_else(|| root.join("target").join("dist"));
            package::package_hosts(
                &root,
                &out,
                version.as_deref().unwrap_or(workspace_version()),
            )
        }
        Commands::PackagePlatform { out, version } => {
            let out = out.unwrap_or_else(|| root.join("target").join("dist"));
            package::package_platform(
                &root,
                &out,
                version.as_deref().unwrap_or(workspace_version()),
            )
        }
        Commands::PackageDesktop { version } => {
            package::stage_desktop_runtime(
                &root,
                version.as_deref().unwrap_or(workspace_version()),
            )?;
            bundle_desktop(&root)
        }
        Commands::PackageServer { version } => {
            server_package::package_server(
                &root,
                version.as_deref().unwrap_or(workspace_version()),
            )?;
            Ok(())
        }
        Commands::PackageNotices {
            out,
            packages,
            version,
            check: _,
        } => match out {
            Some(out) => notices::write_license_files(
                &root,
                &out,
                &notices::Contents::platform(&root, &packages)?,
                version.as_deref().unwrap_or(workspace_version()),
            ),
            None => notices::check_notices(&root),
        },
        Commands::Reset {
            yes,
            artifacts,
            files_dir,
        } => {
            if !yes {
                bail!("refusing to wipe without --yes (see `cargo reset --help`)");
            }
            let files = files_dir.unwrap_or_else(default_files_dir);
            reset_files_dir(&files)?;
            eprintln!("reset files dir {}", files.display());
            if artifacts {
                let dest = default_artifacts(&root);
                if dest.exists() {
                    std::fs::remove_dir_all(&dest)
                        .with_context(|| format!("remove {}", dest.display()))?;
                }
                eprintln!("removed {}", dest.display());
            }
            Ok(())
        }
    }
}

#[derive(Clone, Copy)]
/// Which host binary `dev` / `dev-cli` execs after the platform build.
enum Host {
    /// Long-running `bookclerkd` control-plane host.
    Daemon,
    /// Headless `bookclerk` CLI host.
    Cli,
}

impl Host {
    /// Cargo binary name for this host (`bookclerkd` or `bookclerk`).
    fn binary_name(self) -> &'static str {
        match self {
            Host::Daemon => "bookclerkd",
            Host::Cli => "bookclerk",
        }
    }
}

/// `target/` profile directory name (`release` or `debug`).
fn profile_dir(release: bool) -> &'static str {
    if release {
        "release"
    } else {
        "debug"
    }
}

/// Prepends `target/<profile>` so jail/media-worker/workerd resolve beside hosts.
fn prepend_helper_path(root: &Path, release: bool, cmd: &mut Command) {
    let helper_dir = root.join("target").join(profile_dir(release));
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut paths = vec![helper_dir];
    paths.extend(std::env::split_paths(&path));
    cmd.env("PATH", std::env::join_paths(paths).unwrap_or(path));
}

/// Runs the Tauri CLI on the desktop crate with its packaging config
/// ([`package::tauri_build_command`]), after
/// [`package::stage_desktop_runtime`].
///
/// # Errors
///
/// Returns an error when `cargo tauri` cannot start or fails.
fn bundle_desktop(root: &Path) -> Result<()> {
    let status = package::tauri_build_command(root)
        .status()
        .context("run `cargo tauri build` (install it with `cargo install tauri-cli --locked`)")?;
    if !status.success() {
        bail!("`cargo tauri build` failed ({status})");
    }
    eprintln!(
        "desktop packages -> {}",
        root.join("target").join("release").join("bundle").display()
    );
    Ok(())
}

/// Builds a `cargo` command rooted at the workspace (honors `$CARGO`).
fn cargo(root: &Path) -> Command {
    let mut cmd = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    cmd.current_dir(root);
    cmd
}

/// Builds/installs platform guests, optionally stages extras, then execs the host.
fn dev_host(
    root: &Path,
    release: bool,
    host: Host,
    host_args: &[String],
    optional: bool,
    examples: bool,
    skip_build: bool,
) -> Result<()> {
    let files_dir = default_files_dir();
    let artifacts = default_artifacts(root);

    if !skip_build {
        plugins::build_selection(
            root,
            release,
            plugins::BuildSelection {
                platform: true,
                optional,
                examples,
            },
        )?;
    }
    // Vite output is not a Cargo artifact: refresh even with --skip-build when
    // `ui/src` is newer than `ui/dist` (a `git pull` otherwise serves a stale SPA).
    ensure_ui_dist(root)?;
    let _ = ensure_workerd_for_profile(root, release)?;
    plugins::install_platform(root, &files_dir, release)?;
    if optional || examples {
        plugins::stage_plugins(root, &artifacts, release, optional, examples, &[], true)?;
    }

    let bin = root
        .join("target")
        .join(profile_dir(release))
        .join(host.binary_name());
    if !bin.is_file() {
        bail!(
            "{} missing; run without --skip-build (or `cargo build-app --platform`)",
            bin.display()
        );
    }

    let mut cmd = Command::new(&bin);
    cmd.current_dir(root);
    cmd.args(host_args);
    cmd.env("BOOKCLERK_FILES_DIR", &files_dir);
    if optional || examples {
        cmd.env("BOOKCLERK_PLUGIN_DIRS", &artifacts);
        cmd.env("BOOKCLERK_PLUGIN_ARTIFACTS", &artifacts);
    }
    prepend_helper_path(root, release, &mut cmd);
    cmd.stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());

    let status = cmd
        .status()
        .with_context(|| format!("exec {}", bin.display()))?;
    if status.success() {
        Ok(())
    } else {
        bail!("{} exited with {status}", bin.display());
    }
}

/// Stages optional+example guests and runs the staged-guest e2e suite (`bookclerk-plugin-e2e`).
///
/// With `plugin_ids`, stages only those guests (plus the platform install) and
/// scopes the suite to them via `BOOKCLERK_STAGED_PLUGINS`.
fn test_staged(root: &Path, release: bool, skip_build: bool, plugin_ids: &[String]) -> Result<()> {
    let files_dir = default_files_dir();
    let artifacts = default_artifacts(root);
    let full = plugin_ids.is_empty();
    let stage_skip_build = stage_plugins_skip_build(skip_build, full);
    if !skip_build {
        plugins::build_selection(
            root,
            release,
            plugins::BuildSelection {
                platform: true,
                optional: full,
                examples: full,
            },
        )?;
    }
    let _ = ensure_workerd_for_profile(root, release)?;
    plugins::install_platform(root, &files_dir, release)?;
    plugins::stage_plugins(
        root,
        &artifacts,
        release,
        full,
        full,
        plugin_ids,
        stage_skip_build,
    )?;

    let mut cmd = cargo(root);
    cmd.args([
        "test",
        "-p",
        "bookclerk-plugin-e2e",
        "--test",
        "staged_plugins",
    ]);
    if release {
        cmd.arg("--release");
    }
    cmd.env("BOOKCLERK_PLUGIN_ARTIFACTS", &artifacts);
    cmd.env("BOOKCLERK_FILES_DIR", &files_dir);
    // Everything was just staged; a missing root must fail, not skip.
    cmd.env("BOOKCLERK_REQUIRE_STAGED_PLUGINS", "1");
    if !full {
        cmd.env("BOOKCLERK_STAGED_PLUGINS", plugin_ids.join(","));
    }
    cmd.env(
        "BOOKCLERK_SANDBOX_REQUIRE_ENFORCEMENT",
        std::env::var_os("BOOKCLERK_SANDBOX_REQUIRE_ENFORCEMENT").unwrap_or_else(|| "1".into()),
    );
    prepend_helper_path(root, release, &mut cmd);
    cmd.stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());

    let status = cmd
        .status()
        .context("cargo test -p bookclerk-plugin-e2e --test staged_plugins")?;
    if status.success() {
        Ok(())
    } else {
        bail!("staged plugin test exited with {status}");
    }
}

/// Whether `stage_plugins` should build again during `test-staged`.
///
/// A full run already built platform, optional, and example packages, so
/// staging must not rebuild them. A subset run only built the platform, so
/// selected guests are built while staging. `--skip-build` skips both phases.
fn stage_plugins_skip_build(skip_build: bool, full: bool) -> bool {
    skip_build || full
}

#[cfg(test)]
mod tests {
    use super::stage_plugins_skip_build;

    #[test]
    fn full_staged_test_stages_without_rebuilding() {
        assert!(stage_plugins_skip_build(false, true));
    }

    #[test]
    fn subset_staged_test_builds_selected_guests_while_staging() {
        assert!(!stage_plugins_skip_build(false, false));
    }

    #[test]
    fn skip_build_skips_the_stage_build() {
        assert!(stage_plugins_skip_build(true, true));
        assert!(stage_plugins_skip_build(true, false));
    }
}
