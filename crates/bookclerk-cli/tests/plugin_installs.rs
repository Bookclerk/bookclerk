//! `bookclerk plugins install|approve|versions|rollback|remove` install and
//! move library versions without touching this host's plugin tree.

// Test code: unwrap/expect and plain casts are fine here.
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod common;

use std::path::{Path, PathBuf};

use common::{run_bookclerk, stage_sqlite_plugin, stderr, stdout, write_config};

/// Writes a native fixture plugin archive for `version` and its package JSON.
fn fixture_package(dir: &Path, version: &str) -> (PathBuf, PathBuf) {
    let stage = dir.join(format!("stage-{version}"));
    std::fs::create_dir_all(&stage).unwrap();
    std::fs::write(
        stage.join("plugin.toml"),
        format!(
            "api_version = 3\nid = \"fxcli\"\nversion = \"{version}\"\nruntime = \"native\"\n\
             command = \"./guest\"\nentrypoints = [\"cli\"]\n\n[capabilities.network]\n\
             mode = \"deny\"\n\n[vars]\n\n[[settings]]\nkey = \"mode\"\ntype = \"string\"\n\
             default = \"plain\"\n"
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
