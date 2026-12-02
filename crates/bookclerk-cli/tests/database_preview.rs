//! First-run plugin discovery for the migration preview CLI.
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod common;

use std::{fs, path::Path};

#[test]
fn preview_installs_the_sqlite_bundle_before_resolving_adapter_names() {
    let release = tempfile::tempdir().unwrap();
    let built_exe = Path::new(common::bookclerk_bin());
    let exe = release.path().join(built_exe.file_name().unwrap());
    if fs::hard_link(built_exe, &exe).is_err() {
        fs::copy(built_exe, &exe).unwrap();
    }
    let key =
        bookclerk_plugin_catalog::PluginKey::platform("bookclerk-plugin-database-sqlite", "sqlite")
            .unwrap();
    // Resolution should stop before either guest is launched.
    let bundle = release.path().join("plugins").join(key.fs_id());
    fs::create_dir_all(&bundle).unwrap();
    fs::write(
        bundle.join("plugin.toml"),
        include_str!("../../bookclerk-plugins/platform/database-sqlite/plugin.toml"),
    )
    .unwrap();
    fs::write(
        bundle.join("bookclerk-plugin-database-sqlite"),
        b"unrunnable test adapter",
    )
    .unwrap();
    let files = tempfile::tempdir().unwrap();
    common::write_config(files.path());
    let installed = files.path().join("plugins").join(key.fs_id());
    assert!(!installed.exists());

    // Both spellings can resolve to the same adapter only after the CLI
    // discovers the bundled guest beside its executable and installs it.
    let output = common::bookclerk_command_at(&exe, files.path())
        .args([
            "config",
            "database",
            "migrate",
            "--to",
            key.canonical(),
            "--dry-run",
        ])
        .output()
        .expect("spawn release CLI");
    assert!(!output.status.success());
    let stderr = common::stderr(&output);
    assert!(
        stderr.contains("source and destination resolve to the same database adapter"),
        "{stderr}"
    );
    assert!(installed.join("plugin.toml").is_file());
    assert!(!files.path().join("library.db").exists());
}
