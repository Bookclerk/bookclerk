//! `bookclerk plugins install|approve|versions|rollback|remove` install and
//! move library versions without touching this host's plugin tree.

// Test code: unwrap/expect and plain casts are fine here.
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod common;

use std::path::{Path, PathBuf};

use common::{run_bookclerk, stage_sqlite_plugin, stderr, stdout, write_config};

/// Writes a native fixture plugin archive for `version` and its package JSON.
fn fixture_package(dir: &Path, version: &str) -> (PathBuf, PathBuf) {
    fixture_package_asking(dir, version, "")
}

/// [`fixture_package`] whose `plugin.toml` ends with the lines `asks`.
fn fixture_package_asking(dir: &Path, version: &str, asks: &str) -> (PathBuf, PathBuf) {
    let stage = dir.join(format!("stage-{version}"));
    std::fs::create_dir_all(&stage).unwrap();
    std::fs::write(
        stage.join("plugin.toml"),
        format!(
            "api_version = 3\nid = \"fxcli\"\nversion = \"{version}\"\nruntime = \"native\"\n\
             command = \"./guest\"\nentrypoints = [\"cli\"]\n\n[capabilities.network]\n\
             mode = \"deny\"\n\n[vars]\n\n[[settings]]\nkey = \"mode\"\ntype = \"string\"\n\
             default = \"plain\"\n{asks}"
        ),
    )
    .unwrap();
    std::fs::write(stage.join("guest"), format!("#!/bin/sh\necho {version}\n")).unwrap();
    let archive = dir.join(format!("fxcli-{version}.tar.gz"));
    let status = std::process::Command::new("tar")
        .arg("-czf")
        .arg(&archive)
        .arg("-C")
        .arg(&stage)
        .args(["plugin.toml", "guest"])
        .status()
        .expect("tar");
    assert!(status.success());
    let package = dir.join(format!("fxcli-{version}.json"));
    std::fs::write(
        &package,
        serde_json::to_vec_pretty(&serde_json::json!({
            "schema_version": 1,
            "api_version": 3,
            "kind": "integration",
            "id": "fxcli",
            "artifacts": [{
                "target": bookclerk_plugin_catalog::host_bookclerk_target(),
                "url": format!("file://{}", archive.display()),
                "archive_sha256": "ab".repeat(32),
                "executable": "guest"
            }]
        }))
        .unwrap(),
    )
    .unwrap();
    (archive, package)
}

fn json(output: &std::process::Output) -> serde_json::Value {
    assert!(output.status.success(), "{}", stderr(output));
    serde_json::from_str(&stdout(output)).unwrap_or_else(|err| {
        panic!("json output ({err}): {}", stdout(output));
    })
}

#[test]
fn install_rollback_and_uninstall_move_the_active_version() {
    let files_dir = tempfile::tempdir().unwrap();
    let files = files_dir.path();
    write_config(files);
    stage_sqlite_plugin(files);
    let approved = run_bookclerk(files, &["plugins", "approve", "sqlite", "--yes"], &[]);
    assert!(approved.status.success(), "{}", stderr(&approved));
    let work = tempfile::tempdir().unwrap();
    let (archive_1, package_1) = fixture_package(work.path(), "0.1.0");
    let (archive_2, package_2) = fixture_package(work.path(), "0.2.0");
    let install = |archive: &Path, package: &Path, extra: &[&str]| {
        let mut args = vec![
            "--format",
            "json",
            "plugins",
            "install",
            "fxcli",
            "--archive",
            archive.to_str().unwrap(),
            "--manifest",
            package.to_str().unwrap(),
        ];
        args.extend_from_slice(extra);
        run_bookclerk(files, &args, &[])
    };

    let refused = install(&archive_1, &package_1, &[]);
    assert!(
        !refused.status.success(),
        "unverified publishers need the flag"
    );

    let first = json(&install(
        &archive_1,
        &package_1,
        &["--allow-unverified-publisher"],
    ));
    assert_eq!(first["version"], "0.1.0");
    assert_eq!(first["active"], true, "the first version becomes active");
    assert_eq!(first["approved"], false, "consent is pending");
    assert!(
        first["artifacts"][0]["url"]
            .as_str()
            .unwrap()
            .starts_with("blob:sha256:"),
        "a small archive is stored in the library"
    );

    let approve = run_bookclerk(files, &["plugins", "approve", "fxcli", "--yes"], &[]);
    assert!(approve.status.success(), "{}", stderr(&approve));

    // A second version installs without moving the pointer, then
    // `--activate` moves it and carries the approval forward.
    let parked = json(&install(
        &archive_2,
        &package_2,
        &["--allow-unverified-publisher"],
    ));
    assert_eq!(parked["active"], false);
    let second = json(&install(
        &archive_2,
        &package_2,
        &["--allow-unverified-publisher", "--activate"],
    ));
    assert_eq!(
        second["created"], false,
        "same content is not installed twice"
    );
    assert_eq!(second["active"], true);
    assert_eq!(second["approved"], true, "unchanged consent carries over");

    let versions = json(&run_bookclerk(
        files,
        &["--format", "json", "plugins", "versions", "fxcli"],
        &[],
    ));
    let rows = versions.as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let active: Vec<_> = rows.iter().filter(|r| r["active"] == true).collect();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0]["version"], "0.2.0");

    let rollback = json(&run_bookclerk(
        files,
        &["--format", "json", "plugins", "rollback", "fxcli", "0.1.0"],
        &[],
    ));
    assert_eq!(rollback["version"], "0.1.0");

    let deploy = run_bookclerk(files, &["plugins", "deploy", "fxcli"], &[]);
    assert!(deploy.status.success(), "{}", stderr(&deploy));

    let uninstalled = json(&run_bookclerk(
        files,
        &["--format", "json", "plugins", "uninstall", "fxcli"],
        &[],
    ));
    assert_eq!(uninstalled["deployments_undeployed"], 1);
    let after = json(&run_bookclerk(
        files,
        &["--format", "json", "plugins", "versions", "fxcli"],
        &[],
    ));
    assert!(after
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["active"] == false));

    // Publishing never wrote a host-local install.
    for entry in std::fs::read_dir(files.join("plugins")).unwrap() {
        let path = entry.unwrap().path();
        if let Ok(text) = std::fs::read_to_string(path.join("plugin.toml")) {
            assert!(
                !text.contains("fxcli"),
                "no host-local tree at {}",
                path.display()
            );
        }
    }
    let ledger = std::fs::read_to_string(files.join("install-ledger.json")).unwrap_or_default();
    assert!(!ledger.contains("fxcli"));
}

/// Packs the example theme `reading-room` as `version` with `corners`, and
/// writes its package JSON.
fn theme_package(dir: &Path, version: &str, corners: &str) -> (PathBuf, PathBuf) {
    let example =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/plugins-theme-reading-room");
    let stage = dir.join(format!("theme-{version}"));
    std::fs::create_dir_all(&stage).unwrap();
    let manifest = std::fs::read_to_string(example.join("plugin.toml")).unwrap();
    std::fs::write(
        stage.join("plugin.toml"),
        manifest.replace("version = \"1.0.0\"", &format!("version = \"{version}\"")),
    )
    .unwrap();
    let mut theme: serde_json::Value =
        serde_json::from_slice(&std::fs::read(example.join("theme.json")).unwrap()).unwrap();
    theme["corners"] = corners.into();
    theme.as_object_mut().unwrap().remove("logos");
    theme.as_object_mut().unwrap().remove("$schema");
    std::fs::write(stage.join("theme.json"), theme.to_string()).unwrap();
    let archive = dir.join(format!("theme-{version}.tar.gz"));
    let status = std::process::Command::new("tar")
        .arg("-czf")
        .arg(&archive)
        .arg("-C")
        .arg(&stage)
        .args(["plugin.toml", "theme.json"])
        .status()
        .expect("tar");
    assert!(status.success());
    let package = dir.join(format!("theme-{version}.json"));
    let body = serde_json::json!({
        "schema_version": 1,
        "api_version": 3,
        "kind": "theme",
        "id": "theme_reading_room",
        "artifacts": [{
            "target": "any",
            "url": format!("file://{}", archive.display()),
            "archive_sha256": "ab".repeat(32),
        }]
    });
    std::fs::write(&package, body.to_string()).unwrap();
    (archive, package)
}

/// A theme installs without consent or an instance, `theme` lists it, uses
/// it, says when another version is ready, and uninstalling it goes back to
/// the classic look.
#[test]
fn a_theme_is_installed_used_updated_and_uninstalled() {
    const ID: &str = "theme_reading_room";
    let files_dir = tempfile::tempdir().unwrap();
    let files = files_dir.path();
    write_config(files);
    stage_sqlite_plugin(files);
    let approved = run_bookclerk(files, &["plugins", "approve", "sqlite", "--yes"], &[]);
    assert!(approved.status.success(), "{}", stderr(&approved));
    let work = tempfile::tempdir().unwrap();
    let theme = |args: &[&str]| run_bookclerk(files, &[&["theme"], args].concat(), &[]);
    let theme_json = |args: &[&str]| {
        json(&run_bookclerk(
            files,
            &[&["--format", "json", "theme"], args].concat(),
            &[],
        ))
    };
    let install = |version: &str, corners: &str| {
        let (archive, package) = theme_package(work.path(), version, corners);
        json(&run_bookclerk(
            files,
            &[
                "--format",
                "json",
                "plugins",
                "install",
                ID,
                "--archive",
                archive.to_str().unwrap(),
                "--manifest",
                package.to_str().unwrap(),
                "--allow-unverified-publisher",
                "--activate",
            ],
            &[],
        ))
    };
    let state = || theme_json(&["list"])["themes"][0]["state"].clone();

    let empty = theme_json(&["list"]);
    assert_eq!(empty["themes"], serde_json::json!([]));
    assert!(empty["selected"].is_null());
    assert!(!theme(&["use", ID]).status.success(), "nothing to use yet");

    let first = install("1.0.0", "square");
    assert_eq!(first["active"], true);
    assert_eq!(first["approved"], true, "a theme asks for nothing");
    assert_eq!(state(), "ready");
    let used = theme_json(&["use", ID]);
    assert_eq!(used["changed"], true);
    assert_eq!(used["selected"]["version"], "1.0.0");
    assert_eq!(theme_json(&["use", ID])["changed"], false);
    assert_eq!(state(), "in_use");
    let listed = stdout(&theme(&["list"]));
    assert!(listed.contains("theme_reading_room (in use) "), "{listed}");

    // An update waits until it is applied.
    install("1.1.0", "round");
    assert_eq!(state(), "changed");
    let listed = stdout(&theme(&["list"]));
    assert!(
        listed.contains("a new version is ready to apply"),
        "{listed}"
    );
    assert_eq!(theme_json(&["list"])["selected"]["version"], "1.0.0");
    let used = stdout(&theme(&["use", ID]));
    assert!(
        used.contains("the library now uses ") && used.contains("1.1.0"),
        "{used}"
    );

    // One that breaks a rule is listed with the reason and can't be used.
    let (_, _) = theme_package(work.path(), "2.0.0", "wavy");
    let folder = files.join("plugins/broken-theme");
    std::fs::create_dir_all(&folder).unwrap();
    for file in ["plugin.toml", "theme.json"] {
        let text = std::fs::read_to_string(work.path().join("theme-2.0.0").join(file)).unwrap();
        std::fs::write(folder.join(file), text.replace(ID, "theme_broken")).unwrap();
    }
    let listed = stdout(&theme(&["list"]));
    assert!(listed.contains("can't be used: "), "{listed}");
    assert!(!theme(&["use", "theme_broken"]).status.success());

    let uninstalled = run_bookclerk(files, &["plugins", "uninstall", ID], &[]);
    assert!(uninstalled.status.success(), "{}", stderr(&uninstalled));
    assert!(theme_json(&["list"])["selected"].is_null());
    let reset = stdout(&theme(&["reset"]));
    assert!(reset.contains("already uses the classic look"), "{reset}");
}

/// An event consumer the next version of `fxcli` adds: optional, so it
/// waits for consent without stopping the update's approval.
const OPTIONAL_ASK: &str = "\n[[events.consumers]]\ntype = \"progress_updated\"\n";

/// One the next version cannot run without.
const REQUIRED_ASK: &str = "\n[[events.consumers]]\ntype = \"progress_updated\"\n\
     identity = { required = true, reason = \"Tells listeners apart\" }\n";

/// Writes a registry index on this host that lists `versions` of `fxcli`,
/// each with the lines it adds to the manifest, and returns its path.
fn registry(dir: &Path, versions: &[(&str, &str)]) -> PathBuf {
    use sha2::Digest;
    let mut listed = serde_json::Map::new();
    for (version, asks) in versions {
        let (archive, package) = fixture_package_asking(dir, version, asks);
        let mut package: serde_json::Value =
            serde_json::from_slice(&std::fs::read(package).unwrap()).unwrap();
        let digest = sha2::Sha256::digest(std::fs::read(archive).unwrap());
        package["artifacts"][0]["archive_sha256"] = digest
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
            .into();
        listed.insert((*version).into(), package);
    }
    let index = dir.join("index.json");
    let json = serde_json::json!({
        "schema_version": 1,
        "packages": [{ "name": "community/fxcli", "versions": listed }],
    });
    std::fs::write(&index, serde_json::to_vec(&json).unwrap()).unwrap();
    index
}

/// A library with `fxcli` 0.1.0 installed from a registry and approved,
/// where the registry also lists `0.2.0` asking for `asks` besides.
struct Updatable {
    /// The library's files folder.
    files: tempfile::TempDir,
    /// Holds the registry and its archives.
    _registry: tempfile::TempDir,
}

impl Updatable {
    /// Sets the library up.
    fn new(asks: &str) -> Self {
        let files = tempfile::tempdir().unwrap();
        write_config(files.path());
        stage_sqlite_plugin(files.path());
        let registry_dir = tempfile::tempdir().unwrap();
        let index = registry(registry_dir.path(), &[("0.1.0", ""), ("0.2.0", asks)]);
        let world = Self {
            files,
            _registry: registry_dir,
        };
        let approve = |id: &str| {
            let output = world.run(&["plugins", "approve", id, "--yes"]);
            assert!(output.status.success(), "{}", stderr(&output));
        };
        approve("sqlite");
        let coordinate = format!("registry:file://{}#community/fxcli@0.1.0", index.display());
        let first = json(&world.run(&[
            "--format",
            "json",
            "plugins",
            "install",
            &coordinate,
            "--allow-unverified-publisher",
        ]));
        assert_eq!(first["active"], true, "{first}");
        assert_eq!(first["approved"], false, "{first}");
        approve("fxcli");
        world
    }

    /// Runs `bookclerk` on the library.
    fn run(&self, args: &[&str]) -> std::process::Output {
        run_bookclerk(self.files.path(), args, &[])
    }

    /// Runs `plugins update` with `flags` and returns what it reports for
    /// the one plugin it names.
    fn update(&self, flags: &[&str]) -> serde_json::Value {
        let mut args = vec!["--format", "json", "plugins", "update", "fxcli"];
        args.extend_from_slice(flags);
        let rows = json(&self.run(&args));
        assert_eq!(rows.as_array().unwrap().len(), 1, "{rows}");
        rows[0].clone()
    }

    /// Each installed version, whether it is the active one, and the grant
    /// it runs under (null while it waits for consent), oldest first.
    fn versions(&self) -> Vec<(String, bool, serde_json::Value)> {
        let library = rusqlite::Connection::open(self.files.path().join("library.db")).unwrap();
        let mut rows = library
            .prepare(
                "SELECT v.version, i.version = v.version, v.grant_json
                 FROM plugin_versions v JOIN plugin_installs i ON i.plugin_key = v.plugin_key
                 WHERE v.manifest_id = 'fxcli' ORDER BY v.version",
            )
            .unwrap();
        rows.query_map([], |row| {
            let grant: String = row.get(2)?;
            Ok((
                row.get(0)?,
                row.get(1)?,
                serde_json::from_str(&grant).unwrap_or_default(),
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
    }
}

/// An update that asks for nothing new runs under the approval the version
/// before it had; one that asks for more, but could run without it, does so
/// without the addition.
#[test]
fn an_update_carries_the_approval_and_nothing_more() {
    for asks in ["", OPTIONAL_ASK] {
        let world = Updatable::new(asks);
        let before = world.versions();
        assert_eq!(before.len(), 1);
        assert!(before[0].2.is_object(), "{before:?}");

        let planned = world.update(&["--dry-run"]);
        assert_eq!(planned["to"], "0.2.0", "{planned}");
        assert_eq!(world.versions(), before, "a dry run changed the library");
        let refused = world.run(&["plugins", "update", "fxcli"]);
        assert!(!refused.status.success(), "the publisher is unverified");
        assert_eq!(world.versions(), before, "a refused update left traces");

        let updated = world.update(&["--allow-unverified-publisher"]);
        assert_eq!(updated["from"], "0.1.0", "{updated}");
        assert_eq!(updated["to"], "0.2.0", "{updated}");
        assert_eq!(updated["approved"], true, "{updated}");
        let after = world.versions();
        assert_eq!(after.len(), 2);
        assert!(!after[0].1 && after[1].1, "0.2.0 is active: {after:?}");
        assert_eq!(after[1].2, before[0].2, "{asks:?} changed the approval");

        let again = world.update(&["--allow-unverified-publisher"]);
        assert_eq!(again["up_to_date"], true, "{again}");
    }
}

/// An update that cannot run without something new is approved by nobody
/// but the operator: by `--approve-capabilities`, or by `plugins approve`.
#[test]
fn an_update_asks_before_it_takes_a_new_permission() {
    const NEW: &str = "activity.progress.identity:read";
    let holds_new = |grant: &serde_json::Value| {
        grant["scopes"]
            .as_array()
            .is_some_and(|scopes| scopes.iter().any(|scope| scope == NEW))
    };

    let world = Updatable::new(REQUIRED_ASK);
    let updated = world.update(&["--allow-unverified-publisher"]);
    assert_eq!(updated["to"], "0.2.0", "{updated}");
    assert_eq!(updated["approved"], false, "{updated}");
    let waiting = world.versions();
    assert!(waiting[0].2.is_object() && !holds_new(&waiting[0].2));
    assert!(waiting[1].2.is_null(), "nobody approved it: {waiting:?}");
    let approved = world.run(&["plugins", "approve", "fxcli", "--yes"]);
    assert!(approved.status.success(), "{}", stderr(&approved));
    assert!(holds_new(&world.versions()[1].2));

    let world = Updatable::new(REQUIRED_ASK);
    let updated = world.update(&["--allow-unverified-publisher", "--approve-capabilities"]);
    assert_eq!(updated["approved"], true, "{updated}");
    let versions = world.versions();
    assert!(holds_new(&versions[1].2), "{versions:?}");
    assert!(!holds_new(&versions[0].2), "0.1.0 keeps its own approval");
}

/// Approving an installed plugin again keeps what the operator turned down
/// and says so; `--reset` takes the request as is.
#[test]
fn approving_again_says_what_stays_refused() {
    const SCOPE: &str = "activity.progress:read";
    let world = Updatable::new(OPTIONAL_ASK);
    world.update(&["--allow-unverified-publisher"]);
    let approve = |flags: &[&str]| {
        let mut args = vec!["plugins", "approve", "fxcli", "--yes"];
        args.extend_from_slice(flags);
        let output = world.run(&args);
        assert!(output.status.success(), "{}", stderr(&output));
        let grant = world.versions().pop().unwrap().2;
        let holds = grant["scopes"].to_string().contains(SCOPE);
        (stdout(&output).contains("Refusing scopes: "), holds)
    };
    assert_eq!(approve(&["--refuse-scope", SCOPE]), (true, false));
    assert_eq!(approve(&[]), (true, false));
    assert_eq!(approve(&["--reset"]), (false, true));
}
