//! The license files every Bookclerk package carries (`cargo package-notices`):
//! the project's `LICENSE` and `TRADEMARK.md`, and `THIRD-PARTY-NOTICES.txt`,
//! which names the third-party software in the package with its license texts.
//! The same list goes into [`crate::sbom`]'s `SBOM.cdx.json`, for programs.
//!
//! The crates come from Cargo's own dependency graph, for the packages and
//! features the build used, and their texts from the crates' sources. The npm
//! packages in the web app come from its build
//! (`WEB_LICENSES`), and those in a plugin from the plugin's build
//! (`PLUGIN_LICENSES`). What no lockfile names is listed by hand in
//! `packaging/notices/components.toml`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use walkdir::WalkDir;

use crate::package::{host_target_triple, set_mode};
use crate::plugins::{self, BuildSelection, DiscoveredGuest};
use crate::sbom::{self, SBOM_FILE};

/// The project's own license, at the workspace root and in every package.
const LICENSE_FILE: &str = "LICENSE";

/// The project's trademark policy, an additional term of its license.
const TRADEMARK_FILE: &str = "TRADEMARK.md";

/// The generated list of third-party software.
const NOTICES_FILE: &str = "THIRD-PARTY-NOTICES.txt";

/// First line of [`NOTICES_FILE`], which [`require_license_files`] looks for.
const NOTICES_TITLE: &str = "THIRD-PARTY NOTICES";

/// The npm packages in the web app, which its build writes into `ui/dist`
/// (`build.license` in `ui/vite.config.ts`).
pub(crate) const WEB_LICENSES: &str = "third-party-licenses.json";

/// The npm packages in a plugin's bundled modules, which the plugin's build
/// writes into its folder in the shape of [`WEB_LICENSES`]
/// (`scripts/licenses.ts` of the email notifier).
const PLUGIN_LICENSES: &str = "third-party-licenses.json";

/// Hand-kept list of the software no lockfile names.
const COMPONENTS_FILE: &str = "packaging/notices/components.toml";

/// Folder of the standard license texts, for crates that ship none.
const TEXTS_DIR: &str = "packaging/notices/texts";

/// The standard texts in [`TEXTS_DIR`], in the order they are preferred when
/// a crate offers a choice: `(SPDX id, file)`.
const STANDARD_TEXTS: [(&str, &str); 5] = [
    ("MIT", "mit.txt"),
    ("Apache-2.0", "apache-2.0.txt"),
    ("BSD-3-Clause", "bsd-3-clause.txt"),
    ("BSL-1.0", "bsl-1.0.txt"),
    ("MPL-2.0", "mpl-2.0.txt"),
];

/// Bytes a file with a license's terms has at least. Shorter ones only name
/// the files that hold the terms, which a crate may have left out.
const SHORTEST_LICENSE: usize = 500;

/// The targets packages and images are published for, which
/// [`check_notices`] covers.
const SHIPPED_TARGETS: [&str; 4] = [
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
    "aarch64-apple-darwin",
    "x86_64-pc-windows-msvc",
];

/// The exception for [`FDK_CRATES`], which every package carries.
const FDK_EXCEPTION: &str = include_str!("../../../packaging/notices/texts/fdk-aac-exception.txt");

/// The desktop app's crate.
const DESKTOP_CRATE: &str = "bookclerk-desktop";

/// The hosted demo's seeding tool, which only the demo's image carries.
const DEMO_CRATE: &str = "bookclerk-demo-seed";

/// The crates that carry Fraunhofer's FDK AAC library: the base every crate of
/// its Rust port links, and the C source.
///
/// Its license adds terms the GPL and AGPL don't allow. Bookclerk's own code
/// carries an exception for it ([`FDK_EXCEPTION`]); code ported from
/// other projects under the GPL can't.
const FDK_CRATES: [&str; 2] = ["fdk-aac-rs-fdk", "fdk-aac-sys"];

/// The license the exception for [`FDK_CRATES`] is granted under.
const OWN_LICENSE: &str = "AGPL-3.0-or-later";

/// The crates one package is built from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contents {
    /// Cargo packages the build selected with `-p`.
    pub packages: Vec<String>,
    /// Cargo features it turned on, as `package/feature`.
    pub features: Vec<String>,
}

impl Contents {
    /// What `cargo package-platform` builds, and `extra` packages with it.
    ///
    /// # Arguments
    ///
    /// * `root` - Cargo workspace root directory.
    /// * `extra` - More Cargo packages, such as the demo's storefronts.
    ///
    /// # Errors
    ///
    /// Returns an error when the workspace's packages can't be read.
    pub fn platform(root: &Path, extra: &[String]) -> Result<Self> {
        let mut packages = plugins::packages_for(
            root,
            BuildSelection {
                platform: true,
                ..Default::default()
            },
        )?;
        packages.extend(extra.iter().cloned());
        Ok(Self {
            packages,
            features: Vec::new(),
        })
    }

    /// What `cargo package-desktop` builds: the platform and the window.
    ///
    /// # Arguments
    ///
    /// * `root` - Cargo workspace root directory.
    ///
    /// # Errors
    ///
    /// Returns an error when the workspace's packages can't be read.
    pub fn desktop(root: &Path) -> Result<Self> {
        let mut contents = Self::platform(root, &[DESKTOP_CRATE.to_owned()])?;
        contents.features.push(format!("{DESKTOP_CRATE}/window"));
        Ok(contents)
    }
}

/// Writes the license files of a package built from `contents` for this
/// computer's target into `dir`, replacing earlier ones.
///
/// # Arguments
///
/// * `root` - Cargo workspace root directory, with the web app built.
/// * `dir` - The package's folder; created when missing.
/// * `contents` - What the package was built from.
/// * `version` - The package's version, named in the notices.
///
/// # Errors
///
/// Returns an error when Cargo fails, a component has no license text, the
/// web app wasn't built, `dir` is `root` itself, or a file can't be written.
pub fn write_license_files(
    root: &Path,
    dir: &Path,
    contents: &Contents,
    version: &str,
) -> Result<()> {
    let items = third_party(root, contents, host_target_triple(), &read_metadata(root)?)?;
    write_files(root, dir, "bookclerk", &items, version)
}

/// Writes the license files of one plugin's archive into `dir`, replacing
/// earlier ones: the notices list the crates or npm packages of that plugin
/// only.
///
/// # Arguments
///
/// * `root` - Cargo workspace root directory.
/// * `dir` - The plugin's staged folder.
/// * `guest` - The plugin.
/// * `version` - The package's version, named in the notices.
///
/// # Errors
///
/// As [`write_license_files`], and when the plugin's list of npm packages
/// is missing or out of date.
pub fn write_plugin_license_files(
    root: &Path,
    dir: &Path,
    guest: &DiscoveredGuest,
    version: &str,
) -> Result<()> {
    let mut items = plugin_items(root, guest, host_target_triple(), &read_metadata(root)?)?;
    sort_items(&mut items);
    write_files(root, dir, &guest.id, &items, version)
}

/// Writes the project's license files, and the notices and bill of materials
/// for `items`, into `dir`. `name` is what the package holds.
///
/// # Errors
///
/// Returns an error when `dir` is `root` itself or a file can't be written.
fn write_files(root: &Path, dir: &Path, name: &str, items: &[Item], version: &str) -> Result<()> {
    let notices = render(items, version, build_commit(root).as_deref());
    fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    // Copying a file onto itself would empty it.
    let real =
        |path: &Path| fs::canonicalize(path).with_context(|| format!("resolve {}", path.display()));
    if real(dir)? == real(root)? {
        bail!("write the license files to a folder other than the repository's own");
    }
    for file in [LICENSE_FILE, TRADEMARK_FILE] {
        let source = root.join(file);
        fs::copy(&source, dir.join(file)).with_context(|| format!("copy {}", source.display()))?;
        set_mode(&dir.join(file), 0o644)?;
    }
    let path = dir.join(NOTICES_FILE);
    fs::write(&path, notices).with_context(|| format!("write {}", path.display()))?;
    set_mode(&path, 0o644)?;
    let path = dir.join(SBOM_FILE);
    fs::write(&path, sbom::render(name, items, version)?)
        .with_context(|| format!("write {}", path.display()))?;
    set_mode(&path, 0o644)?;
    require_license_files(dir)
}

/// The commit being built: `BOOKCLERK_BUILD_COMMIT` when the build passes one
/// (an image's build has no `.git`), else what is checked out in `root`.
fn build_commit(root: &Path) -> Option<String> {
    let given = std::env::var("BOOKCLERK_BUILD_COMMIT").ok();
    given.filter(|commit| !commit.is_empty()).or_else(|| {
        let output = Command::new("git")
            .current_dir(root)
            .args(["rev-parse", "HEAD"])
            .output()
            .ok()?;
        let commit = String::from_utf8(output.stdout).ok()?.trim().to_owned();
        (output.status.success() && !commit.is_empty()).then_some(commit)
    })
}

/// Checks that `dir` holds the license files every package carries, and its
/// software bill of materials.
///
/// # Arguments
///
/// * `dir` - A package's folder, staged or installed.
///
/// # Errors
///
/// Returns an error naming the first file that is missing or empty, or
/// notices or a bill of materials this tool didn't write.
pub fn require_license_files(dir: &Path) -> Result<()> {
    for file in [LICENSE_FILE, TRADEMARK_FILE, NOTICES_FILE] {
        let path = dir.join(file);
        let text = fs::read_to_string(&path)
            .with_context(|| format!("the package is missing {}", path.display()))?;
        if text.trim().is_empty() {
            bail!("{} is empty", path.display());
        }
        if file == NOTICES_FILE && !text.starts_with(NOTICES_TITLE) {
            bail!("{} is not the generated notices", path.display());
        }
    }
    sbom::require(dir)
}

/// Checks, without building anything, that the notices of every package can
/// be written for every target Bookclerk ships: each crate and component has
/// a license text, and no hand-kept component is left over. The packages
/// include each plugin's archive (`cargo package-plugins`). Checks too that
/// no program links FDK AAC with GPL code that has no exception for it.
///
/// The web app's npm packages are checked only once it is built.
///
/// # Arguments
///
/// * `root` - Cargo workspace root directory.
///
/// # Errors
///
/// Returns an error naming what has no license text, a component no package
/// contains, or a program that mixes FDK AAC with code under the GPL alone.
pub fn check_notices(root: &Path) -> Result<()> {
    let metadata = read_metadata(root)?;
    let optional = plugins::discover_optional(root)?;
    let mut demo = vec![DEMO_CRATE.to_owned()];
    demo.extend(optional.iter().filter_map(|guest| guest.package.clone()));
    let shipped = [
        Contents::desktop(root)?,
        Contents::platform(root, &cargo_packages(&metadata, demo))?,
    ];
    let programs: BTreeSet<&str> = shipped
        .iter()
        .flat_map(|contents| contents.packages.iter().map(String::as_str))
        .collect();
    check_fdk(root, &programs, &metadata)?;
    check_contents(root, &shipped, &optional, &metadata)
}

/// Checks that each of `programs` that links one of [`FDK_CRATES`] links no crate
/// [`needs_exception`] names, with every feature on and on every system.
///
/// # Errors
///
/// Returns an error naming the program and the crate, or when Cargo fails.
fn check_fdk(root: &Path, programs: &BTreeSet<&str>, metadata: &Metadata) -> Result<()> {
    for program in programs {
        let mut args = vec!["tree", "--locked", "--edges", "normal", "--prefix", "none"];
        args.extend(["--format", "{p}", "--target", "all", "--all-features"]);
        args.extend(["-p", program]);
        let linked = parse_tree(&run_cargo(root, &args)?)?;
        let Some(fdk) = FDK_CRATES
            .into_iter()
            .find(|fdk| linked.iter().any(|(name, _)| name == fdk))
        else {
            continue;
        };
        let mixed = metadata.packages.iter().find(|krate| {
            linked.contains(&(krate.name.clone(), krate.version.clone()))
                && needs_exception(krate, metadata)
        });
        if let Some(krate) = mixed {
            bail!(
                "{program} links {fdk} and {}, whose license ({}) does not allow that; \
                 see docs/contributing/licensing.md",
                krate.name,
                krate.license.as_deref().unwrap_or_default()
            );
        }
        eprintln!("{program}: links {fdk}, and no code under the GPL alone");
    }
    Ok(())
}

/// Whether some of a crate's code can only be had under the GPL or AGPL,
/// without Bookclerk's own exception for FDK AAC.
///
/// The LGPL is not counted: it lets a program link anything beside the
/// library.
fn needs_exception(krate: &CratePackage, metadata: &Metadata) -> bool {
    let own = metadata.workspace_members.contains(&krate.id);
    let license = krate.license.as_deref().unwrap_or_default();
    license.split(" AND ").any(|part| {
        part.split(" OR ")
            .flat_map(|choice| choice.split('/'))
            .map(|id| id.trim_matches(|c: char| c.is_whitespace() || "()".contains(c)))
            .all(|id| {
                (id.starts_with("GPL-") || id.starts_with("AGPL-")) && !(own && id == OWN_LICENSE)
            })
    })
}

/// Does [`check_notices`] for packages built from `shipped` and the archives
/// of `guests`.
///
/// # Errors
///
/// As [`check_notices`].
fn check_contents(
    root: &Path,
    shipped: &[Contents],
    guests: &[DiscoveredGuest],
    metadata: &Metadata,
) -> Result<()> {
    let web_built = root.join("ui/dist").join(WEB_LICENSES).is_file();
    if !web_built {
        eprintln!("ui/dist is not built: skipping the web app's npm packages");
    }
    let mut unused: BTreeSet<String> = read_components(root)?.into_iter().map(|c| c.name).collect();
    for contents in shipped {
        for target in SHIPPED_TARGETS {
            let mut items = cargo_items(root, contents, target, metadata)?;
            if web_built {
                items.extend(web_items(root)?);
            }
            for item in &items {
                unused.remove(&item.name);
            }
            eprintln!(
                "{target}: {} third-party components in {}",
                items.len(),
                contents.packages.join(", ")
            );
        }
    }
    for guest in guests {
        for target in SHIPPED_TARGETS {
            let items = plugin_items(root, guest, target, metadata)
                .with_context(|| format!("the notices of plugin `{}`", guest.id))?;
            for item in &items {
                unused.remove(&item.name);
            }
            eprintln!(
                "{target}: {} third-party components in plugin {}",
                items.len(),
                guest.id
            );
        }
    }
    if let Some(name) = unused.first() {
        bail!("{COMPONENTS_FILE} lists `{name}`, which no package contains");
    }
    Ok(())
}

/// Keeps the names in `wanted` that are Cargo workspace members; a workerd
/// guest's package is an npm one.
fn cargo_packages(metadata: &Metadata, wanted: Vec<String>) -> Vec<String> {
    let members: BTreeSet<&str> = metadata.workspace_packages().collect();
    wanted
        .into_iter()
        .filter(|name| members.contains(name.as_str()))
        .collect()
}

/// One piece of third-party software and its license texts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Item {
    /// Its name, as its own project spells it.
    pub(crate) name: String,
    /// Its version; empty when the source names it instead.
    pub(crate) version: String,
    /// Its license, as an SPDX expression where it has one.
    pub(crate) license: String,
    /// Where its source is.
    pub(crate) url: String,
    /// Its package URL, which vulnerability databases look it up by; `None`
    /// for what no registry or release names.
    pub(crate) purl: Option<String>,
    /// A copyright line that is not in its texts; empty when they have it.
    pub(crate) copyright: String,
    /// The full license texts it came with, or the standard ones.
    pub(crate) texts: Vec<String>,
}

/// Everything third-party in a package, sorted by name.
///
/// # Errors
///
/// As [`write_license_files`].
fn third_party(
    root: &Path,
    contents: &Contents,
    target: &str,
    metadata: &Metadata,
) -> Result<Vec<Item>> {
    let mut items = cargo_items(root, contents, target, metadata)?;
    items.extend(web_items(root)?);
    sort_items(&mut items);
    Ok(items)
}

/// Puts `items` in the order the notices list them: by name, then version.
fn sort_items(items: &mut [Item]) {
    items.sort_by_key(|item| (item.name.to_lowercase(), item.version.clone()));
}

/// Everything third-party in one plugin's archive for `target`: the crates a
/// native plugin links, or the npm packages in a workerd plugin's modules,
/// and the hand-kept components that come with either.
///
/// # Errors
///
/// Returns an error when Cargo fails, something has no license text, or the
/// plugin's list of npm packages is missing or out of date.
fn plugin_items(
    root: &Path,
    guest: &DiscoveredGuest,
    target: &str,
    metadata: &Metadata,
) -> Result<Vec<Item>> {
    if guest.runtime != "workerd" {
        let package = guest
            .package
            .clone()
            .with_context(|| format!("native plugin `{}` has no Cargo package", guest.id))?;
        let contents = Contents {
            packages: vec![package],
            features: Vec::new(),
        };
        return cargo_items(root, &contents, target, metadata);
    }
    let mut items = bundled_items(root, &guest.dir)?;
    let name = plugins::read_npm_package(&guest.dir)?.unwrap_or_default();
    let names = BTreeSet::from([name.as_str()]);
    for component in read_components(root)? {
        // Components without `with` are in every package of compiled Rust.
        if !component.with.is_empty() && component.is_in(&names, target) {
            items.push(component.into_item(root)?);
        }
    }
    Ok(items)
}

/// The npm packages in the modules of the workerd plugin in `dir`, from the
/// list its build writes ([`PLUGIN_LICENSES`]).
///
/// # Errors
///
/// Returns an error when the plugin has npm dependencies and no list, when
/// the list names a version the plugin's lockfile doesn't have, or when a
/// package has no license text.
fn bundled_items(root: &Path, dir: &Path) -> Result<Vec<Item>> {
    let locked = npm_dependencies(dir)?;
    let path = dir.join(PLUGIN_LICENSES);
    if !path.is_file() {
        if let Some((name, _)) = locked.first() {
            bail!(
                "{} is missing, and the plugin depends on the npm package {name}: its build \
                 must write the packages it bundles there; see docs/contributing/licensing.md",
                path.display()
            );
        }
        return Ok(Vec::new());
    }
    let packages = read_npm_list(&path)?;
    for package in &packages {
        if !locked.contains(&(package.name.clone(), package.version.clone())) {
            bail!(
                "{} lists {} {}, which the plugin's package-lock.json does not have: \
                 build the plugin again (`npm run build`)",
                path.display(),
                package.name,
                package.version
            );
        }
    }
    packages
        .into_iter()
        .map(|package| web_item(root, package))
        .collect()
}

/// The one field of a `package-lock.json` this module reads.
#[derive(Debug, Deserialize)]
struct NpmLock {
    /// Every installed package, by its folder; the project itself is `""`.
    packages: BTreeMap<String, NpmLocked>,
}

/// One package in a [`NpmLock`].
#[derive(Debug, Deserialize)]
struct NpmLocked {
    /// Its version; a linked folder has none.
    version: Option<String>,
    /// Whether only the project's development needs it.
    #[serde(default)]
    dev: bool,
}

/// The npm packages, as `(name, version)`, that the project in `dir` depends
/// on outside development. The repository's own packages, which it links as
/// folders, are left out.
///
/// # Errors
///
/// Returns an error when `package-lock.json` exists but can't be read.
fn npm_dependencies(dir: &Path) -> Result<BTreeSet<(String, String)>> {
    let path = dir.join("package-lock.json");
    if !path.is_file() {
        return Ok(BTreeSet::new());
    }
    let text = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    let lock: NpmLock =
        serde_json::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
    Ok(lock
        .packages
        .into_iter()
        .filter(|(_, package)| !package.dev)
        .filter_map(|(folder, package)| {
            let (_, name) = folder.rsplit_once("node_modules/")?;
            Some((name.to_owned(), package.version?))
        })
        .collect())
}

/// The third-party crates in a package, and the hand-kept components that
/// come with its crates.
///
/// # Errors
///
/// Returns an error when Cargo fails or something has no license text.
fn cargo_items(
    root: &Path,
    contents: &Contents,
    target: &str,
    metadata: &Metadata,
) -> Result<Vec<Item>> {
    let linked = linked_crates(root, contents, target)?;
    let mut items = Vec::new();
    for (name, version) in &linked {
        let krate = metadata
            .packages
            .iter()
            .find(|p| p.name == *name && p.version == *version)
            .with_context(|| format!("cargo metadata has no {name} {version}"))?;
        if !metadata.workspace_members.contains(&krate.id) {
            items.push(crate_item(root, krate)?);
        }
    }
    let names: BTreeSet<&str> = linked.iter().map(|(name, _)| name.as_str()).collect();
    for component in read_components(root)? {
        if component.is_in(&names, target) {
            items.push(component.into_item(root)?);
        }
    }
    Ok(items)
}

/// What `cargo metadata` says about every crate in the lockfile.
#[derive(Debug, Deserialize)]
struct Metadata {
    /// Every crate, the workspace's own included.
    packages: Vec<CratePackage>,
    /// Ids of the workspace's own crates.
    workspace_members: BTreeSet<String>,
}

impl Metadata {
    /// Names of the workspace's own crates.
    fn workspace_packages(&self) -> impl Iterator<Item = &str> {
        self.packages
            .iter()
            .filter(|p| self.workspace_members.contains(&p.id))
            .map(|p| p.name.as_str())
    }
}

/// One crate in [`Metadata`].
#[derive(Debug, Clone, Deserialize)]
struct CratePackage {
    /// Cargo's own id of the crate.
    id: String,
    /// The crate's name.
    name: String,
    /// Its version.
    version: String,
    /// Its SPDX license expression.
    license: Option<String>,
    /// The people its manifest names.
    #[serde(default)]
    authors: Vec<String>,
    /// Its repository's address.
    repository: Option<String>,
    /// The registry it came from; `None` for a folder of this repository.
    source: Option<String>,
    /// Its `Cargo.toml`, in the unpacked source.
    manifest_path: PathBuf,
}

/// Reads [`Metadata`], downloading any crate source that is missing.
///
/// # Errors
///
/// Returns an error when Cargo fails or prints something else.
fn read_metadata(root: &Path) -> Result<Metadata> {
    // Every feature, so the window's and the decoders' crates are there too.
    let args = [
        "metadata",
        "--format-version",
        "1",
        "--locked",
        "--all-features",
    ];
    let printed = run_cargo(root, &args)?;
    serde_json::from_str(&printed).context("parse cargo metadata")
}

/// Runs Cargo in the workspace and returns what it printed.
///
/// # Errors
///
/// Returns an error when Cargo can't be started or fails.
fn run_cargo<S: AsRef<std::ffi::OsStr>>(root: &Path, args: &[S]) -> Result<String> {
    let output = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .current_dir(root)
        .args(args)
        .stderr(std::process::Stdio::inherit())
        .output()
        .context("run cargo")?;
    if !output.status.success() {
        bail!("cargo failed ({})", output.status);
    }
    String::from_utf8(output.stdout).context("read cargo's output")
}

/// The `(name, version)` of every crate linked into `contents` for `target`:
/// its own crates and their normal dependencies, without build scripts and
/// procedural macros, which run on the builder and don't ship.
///
/// # Errors
///
/// Returns an error when Cargo fails.
fn linked_crates(
    root: &Path,
    contents: &Contents,
    target: &str,
) -> Result<BTreeSet<(String, String)>> {
    let features = contents.features.join(",");
    let mut args = vec!["tree", "--locked", "--edges", "normal,no-proc-macro"];
    args.extend(["--prefix", "none", "--format", "{p}", "--target", target]);
    args.extend(["--features", &features]);
    for package in &contents.packages {
        args.extend(["-p", package]);
    }
    parse_tree(&run_cargo(root, &args)?)
}

/// Reads the `<name> v<version> [...]` lines `cargo tree` prints.
///
/// # Errors
///
/// Returns an error for a line of another shape, or no lines.
fn parse_tree(printed: &str) -> Result<BTreeSet<(String, String)>> {
    let mut crates = BTreeSet::new();
    for line in printed.lines().filter(|line| !line.trim().is_empty()) {
        let mut words = line.split(' ');
        let (Some(name), Some(version)) = (
            words.next(),
            words.next().and_then(|word| word.strip_prefix('v')),
        ) else {
            bail!("cargo tree printed `{line}`");
        };
        crates.insert((name.to_owned(), version.to_owned()));
    }
    if crates.is_empty() {
        bail!("cargo tree listed no crates");
    }
    Ok(crates)
}

/// The notice of a third-party crate, with the license files in its source
/// or, when it has none, the standard text of its license.
///
/// # Errors
///
/// Returns an error when the crate has neither.
fn crate_item(root: &Path, krate: &CratePackage) -> Result<Item> {
    let dir = krate
        .manifest_path
        .parent()
        .with_context(|| format!("{} has no folder", krate.manifest_path.display()))?;
    let license = krate.license.clone().unwrap_or_default();
    let mut texts = Vec::new();
    let mut has_terms = false;
    for path in license_files(dir, &license)? {
        let bytes = fs::read(&path).with_context(|| format!("read {}", path.display()))?;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        has_terms |= is_own(dir, &path) && holds_terms(&path, &text);
        texts.push(text);
    }
    let mut copyright = String::new();
    if !has_terms {
        // Vendored C sources may still have brought texts of their own.
        texts.extend(standard_texts(root, &license).with_context(|| {
            format!(
                "{} {} ships no license file: add the standard text of `{license}` to {TEXTS_DIR}",
                krate.name, krate.version
            )
        })?);
        copyright = if krate.authors.is_empty() {
            format!("Copyright (c) the {} authors", krate.name)
        } else {
            // Names only: the addresses are for the crate's registry entry.
            let names: Vec<&str> = krate
                .authors
                .iter()
                .map(|author| author.split('<').next().unwrap_or_default().trim())
                .collect();
            format!("Copyright (c) {}", names.join(", "))
        };
    }
    let url = match (&krate.source, &krate.repository) {
        (Some(source), _) if source.starts_with("registry+") => {
            format!("https://crates.io/crates/{}/{}", krate.name, krate.version)
        }
        (_, Some(repository)) => repository.clone(),
        (Some(source), None) => source.clone(),
        (None, None) => bail!("{} names no repository", krate.name),
    };
    // A crate from a repository instead of crates.io may differ from the
    // registry's crate of that name and version.
    let purl = url
        .starts_with("https://crates.io/")
        .then(|| sbom::cargo_purl(&krate.name, &krate.version));
    Ok(Item {
        name: krate.name.clone(),
        version: krate.version.clone(),
        license: if license.is_empty() {
            "see its text".to_owned()
        } else {
            license
        },
        url,
        purl,
        copyright,
        texts,
    })
}

/// Whether `name` is what projects call a file with license terms.
fn is_license_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    ["licen", "copying", "copyright", "notice", "unlicense"]
        .iter()
        .any(|start| lower.starts_with(start) || lower.contains("-licen"))
        && is_code_free(name)
}

/// Whether `name` is not that of source code or data.
fn is_code_free(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let code = [".rs", ".c", ".h", ".py", ".toml", ".json", ".html"];
    !code.iter().any(|end| name.ends_with(end))
}

/// Whether `dir` is a folder of license texts, as in the REUSE layout.
fn is_license_dir(dir: &Path) -> bool {
    dir.file_name().is_some_and(|name| {
        ["license", "licenses"].contains(&&*name.to_string_lossy().to_lowercase())
    })
}

/// Whether `path` is one of the crate's own license files: at the top of the
/// crate in `dir`, or in its folder of license texts.
fn is_own(dir: &Path, path: &Path) -> bool {
    path.parent().is_some_and(|parent| {
        parent == dir || (parent.parent() == Some(dir) && is_license_dir(parent))
    })
}

/// Whether `text`, from the file `path`, holds the terms of a license rather
/// than adding to them or naming files that do.
fn holds_terms(path: &Path, text: &str) -> bool {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let extra = name.starts_with("notice") || name.starts_with("copyright");
    !extra && text.trim().len() >= SHORTEST_LICENSE
}

/// The license files in a crate's source, those of the C libraries it
/// vendors included, sorted by path.
///
/// Of a crate offered under the MIT license or another, only the MIT text is
/// kept: Bookclerk takes that choice.
///
/// # Errors
///
/// Returns an error when the folder can't be read.
fn license_files(dir: &Path, license: &str) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in WalkDir::new(dir).sort_by_file_name() {
        let entry = entry.with_context(|| format!("walk {}", dir.display()))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let empty = entry.metadata().is_ok_and(|meta| meta.len() == 0);
        let listed = is_license_name(&name)
            || (is_code_free(&name) && entry.path().parent().is_some_and(is_license_dir));
        if entry.file_type().is_file() && listed && !empty {
            files.push(entry.into_path());
        }
    }
    let named = |path: &PathBuf, word: &str| {
        is_own(dir, path)
            && path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().to_lowercase().contains(word))
    };
    if !license.contains("AND") && files.iter().any(|path| named(path, "mit")) {
        files.retain(|path| !named(path, "apache"));
    }
    Ok(files)
}

/// The standard texts for an SPDX expression: all of those joined by `AND`,
/// or the first of a choice.
///
/// # Errors
///
/// Returns an error when a needed text is not in [`STANDARD_TEXTS`].
fn standard_texts(root: &Path, license: &str) -> Result<Vec<String>> {
    let ids: Vec<&str> = license
        .split(|c: char| c.is_whitespace() || "()/".contains(c))
        .filter(|word| !matches!(*word, "" | "OR" | "AND"))
        .collect();
    let mut known = STANDARD_TEXTS.iter().filter(|(id, _)| ids.contains(id));
    let files: Vec<&str> = if license.contains("AND") {
        let all: Vec<&str> = known.map(|(_, file)| *file).collect();
        if all.len() != ids.len() {
            bail!("no standard text for part of `{license}`");
        }
        all
    } else {
        known.next().map(|(_, file)| *file).into_iter().collect()
    };
    if files.is_empty() {
        bail!("no standard text for `{license}`");
    }
    files
        .into_iter()
        .map(|file| read_text(root, &format!("{TEXTS_DIR}/{file}")))
        .collect()
}

/// Reads a file of the repository.
///
/// # Errors
///
/// Returns an error when the file is missing, blank or not UTF-8.
fn read_text(root: &Path, path: &str) -> Result<String> {
    let text = fs::read_to_string(root.join(path)).with_context(|| format!("read {path}"))?;
    if text.trim().is_empty() {
        bail!("{path} is empty");
    }
    Ok(text)
}

/// The whole of [`COMPONENTS_FILE`].
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Components {
    /// Its `[[component]]` entries.
    component: Vec<Component>,
}

/// One `[[component]]` of [`COMPONENTS_FILE`], which describes the fields.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Component {
    /// Its name and, in brackets, what of it is used.
    name: String,
    /// Its license, as an SPDX expression where one exists.
    license: String,
    /// Where its source is.
    url: String,
    /// A copyright line its texts don't have.
    #[serde(default)]
    copyright: String,
    /// The version in use, when it is stated here.
    #[serde(default)]
    version: String,
    /// The file that holds the version in use.
    pin: Option<Pin>,
    /// The crates that bring it into a package; empty for every package.
    #[serde(default)]
    with: Vec<String>,
    /// The one system it ships on; `None` for all.
    target_os: Option<TargetOs>,
    /// License texts, as paths from the repository root.
    texts: Vec<String>,
}

/// A JSON file of the repository that pins a component.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pin {
    /// Its path from the repository root.
    file: String,
    /// The top-level key that holds the version.
    key: String,
}

/// An operating system a component is limited to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum TargetOs {
    /// Linux.
    Linux,
    /// macOS.
    Macos,
    /// Windows.
    Windows,
}

impl TargetOs {
    /// Whether the rustc triple `target` is this system.
    fn matches(self, target: &str) -> bool {
        target.contains(match self {
            Self::Linux => "-linux-",
            Self::Macos => "-apple-darwin",
            Self::Windows => "-windows-",
        })
    }
}

impl Component {
    /// Whether a package with `crates`, built for `target`, contains it.
    fn is_in(&self, crates: &BTreeSet<&str>, target: &str) -> bool {
        let here = self.target_os.is_none_or(|os| os.matches(target));
        here && (self.with.is_empty() || self.with.iter().any(|c| crates.contains(c.as_str())))
    }

    /// Its notice.
    ///
    /// # Errors
    ///
    /// Returns an error when it lists no text, or a text or the pin can't be
    /// read.
    fn into_item(self, root: &Path) -> Result<Item> {
        let version = match &self.pin {
            Some(pin) => {
                let json: HashMap<String, serde_json::Value> =
                    serde_json::from_str(&read_text(root, &pin.file)?)
                        .with_context(|| format!("parse {}", pin.file))?;
                json.get(&pin.key)
                    .and_then(|value| value.as_str())
                    .with_context(|| format!("{} has no `{}`", pin.file, pin.key))?
                    .to_owned()
            }
            None => self.version,
        };
        if self.texts.is_empty() {
            bail!(
                "{COMPONENTS_FILE} lists no license text for `{}`",
                self.name
            );
        }
        let texts = self
            .texts
            .iter()
            .map(|path| read_text(root, path))
            .collect::<Result<_>>()?;
        Ok(Item {
            purl: sbom::github_purl(&self.url, &version),
            name: self.name,
            version,
            license: self.license,
            url: self.url,
            copyright: self.copyright,
            texts,
        })
    }
}

/// Reads [`COMPONENTS_FILE`].
///
/// # Errors
///
/// Returns an error when it is missing or malformed.
fn read_components(root: &Path) -> Result<Vec<Component>> {
    let file: Components = toml::from_str(&read_text(root, COMPONENTS_FILE)?)
        .with_context(|| format!("parse {COMPONENTS_FILE}"))?;
    Ok(file.component)
}

/// One npm package in [`WEB_LICENSES`], as Vite writes it, or in
/// [`PLUGIN_LICENSES`].
#[derive(Debug, Deserialize)]
struct WebPackage {
    /// Its npm name.
    name: String,
    /// Its version.
    version: String,
    /// Its SPDX license expression.
    identifier: Option<String>,
    /// Its license file's text.
    text: Option<String>,
}

/// The npm packages in the built web app.
///
/// # Errors
///
/// Returns an error when the web app isn't built, or a package in it has no
/// license text.
fn web_items(root: &Path) -> Result<Vec<Item>> {
    let path = root.join("ui/dist").join(WEB_LICENSES);
    read_npm_list(&path)
        .context("build the web app again (`npm run build` in ui/)")?
        .into_iter()
        .map(|package| web_item(root, package))
        .collect()
}

/// Reads a build's list of the npm packages it bundled.
///
/// # Errors
///
/// Returns an error when the file is missing, malformed or lists nothing.
fn read_npm_list(path: &Path) -> Result<Vec<WebPackage>> {
    let text = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    let packages: Vec<WebPackage> =
        serde_json::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
    if packages.is_empty() {
        bail!("{} lists no packages", path.display());
    }
    Ok(packages)
}

/// The notice of an npm package in the web app or a plugin.
///
/// # Errors
///
/// Returns an error when it has no license text and no standard one fits.
fn web_item(root: &Path, package: WebPackage) -> Result<Item> {
    let license = package.identifier.unwrap_or_default();
    let mut copyright = String::new();
    let texts = match package.text.filter(|text| !text.trim().is_empty()) {
        Some(text) => vec![text],
        None => {
            copyright = format!("Copyright (c) the {} authors", package.name);
            standard_texts(root, &license)
                .with_context(|| format!("npm package {} ships no license file", package.name))?
        }
    };
    Ok(Item {
        url: format!(
            "https://www.npmjs.com/package/{}/v/{}",
            package.name, package.version
        ),
        purl: Some(sbom::npm_purl(&package.name, &package.version)),
        name: package.name,
        version: package.version,
        license: if license.is_empty() {
            "see its text".to_owned()
        } else {
            license
        },
        copyright,
        texts,
    })
}

/// Writes the notices: every component, then every distinct license text
/// with the components it applies to.
///
/// # Arguments
///
/// * `items` - The third-party software, in the order to list it.
/// * `version` - The package's version.
/// * `commit` - The commit it was built from, when known.
fn render(items: &[Item], version: &str, commit: Option<&str>) -> String {
    let source = match commit.filter(|commit| !commit.is_empty()) {
        Some(commit) => format!("https://github.com/Bookclerk/bookclerk/tree/{commit}"),
        None => "https://github.com/Bookclerk/bookclerk".to_owned(),
    };
    let mut out = format!(
        "{NOTICES_TITLE}\n\n\
         Bookclerk {version} is free software under the GNU Affero General Public\n\
         License, version 3 or later: see {LICENSE_FILE}, and {TRADEMARK_FILE} for its name\n\
         and logo. Its source is at\n\
         {source}\n\n\
         {FDK_EXCEPTION}\n"
    );
    if items.is_empty() {
        out.push_str("It contains no third-party software.\n");
        return out;
    }
    out.push_str(
        "It contains the third-party software listed here, each under its own\n\
         license. The full license texts follow the list. The source of each\n\
         component is at the address below its name. Where a component offers a\n\
         choice of licenses, Bookclerk uses it under one whose text is included.\n\n\n\
         COMPONENTS\n\n",
    );
    let mut texts: Vec<&str> = Vec::new();
    let mut users: BTreeMap<String, (usize, Vec<String>)> = BTreeMap::new();
    for item in items {
        let mut title = item.name.clone();
        if !item.version.is_empty() {
            title = format!("{title} {}", item.version);
        }
        // Writing to a `String` cannot fail.
        let _ = writeln!(out, "{title}\n    {}\n    {}", item.license, item.url);
        if !item.copyright.is_empty() {
            let _ = writeln!(out, "    {}", item.copyright);
        }
        for text in &item.texts {
            // Copies that differ only in line breaks are one text.
            let key = text.split_whitespace().collect::<Vec<_>>().join(" ");
            let (_, names) = users.entry(key).or_insert_with(|| {
                texts.push(text);
                (texts.len() - 1, Vec::new())
            });
            if !names.contains(&title) {
                names.push(title.clone());
            }
        }
    }
    out.push_str("\n\nLICENSE TEXTS\n");
    let mut by_text: Vec<&(usize, Vec<String>)> = users.values().collect();
    by_text.sort_by_key(|(index, _)| *index);
    for ((_, names), text) in by_text.into_iter().zip(texts) {
        let _ = write!(out, "\n{}\nFor:\n", "=".repeat(78));
        for name in names {
            let _ = writeln!(out, "  {name}");
        }
        out.push('\n');
        for line in text.trim_matches(['\n', '\r']).lines() {
            out.push_str(line.trim_end());
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
#[path = "notices_tests.rs"]
mod tests;
