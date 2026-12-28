//! `bookclerk plugins config set|unset` against a real library: a secret
//! read from stdin is saved together with the settings revision, and a
//! refused value changes neither.

// Test code: unwrap/expect and plain casts are fine here.
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod common;

use std::io::Write as _;
use std::path::Path;
use std::process::{Output, Stdio};

use common::{bookclerk_command, run_bookclerk, stage_sqlite_plugin, stderr, stdout, write_config};

/// The plugin the test installs, with one plain and one secret setting.
const MANIFEST: &str = r#"api_version = 3
id = "fxconfig"
version = "0.1.0"
runtime = "native"
command = "./guest"
entrypoints = ["cli"]

[capabilities.network]
mode = "deny"

[vars]

[secrets]

[[settings]]
key = "bucket"
label = "Bucket"
type = "string"

[[settings]]
key = "token"
label = "Token"
type = "secret"
"#;

/// Installs the fixture from an archive under `work`.
fn install_fixture(files: &Path, work: &Path) {
    let stage = work.join("stage");
    std::fs::create_dir_all(&stage).unwrap();
    std::fs::write(stage.join("plugin.toml"), MANIFEST).unwrap();
    std::fs::write(stage.join("guest"), "#!/bin/sh\necho ok\n").unwrap();
    let archive = work.join("fxconfig.tar.gz");
    let status = std::process::Command::new("tar")
        .arg("-czf")
        .arg(&archive)
        .arg("-C")
        .arg(&stage)
        .args(["plugin.toml", "guest"])
        .status()
        .expect("tar");
    assert!(status.success());
    let package = work.join("fxconfig.json");
    let body = serde_json::json!({
        "schema_version": 1,
        "api_version": 3,
        "kind": "integration",
        "id": "fxconfig",
        "artifacts": [{
            "target": bookclerk_plugin_catalog::host_bookclerk_target(),
            "url": format!("file://{}", archive.display()),
            "archive_sha256": "ab".repeat(32),
            "executable": "guest"
        }]
    });
    std::fs::write(&package, body.to_string()).unwrap();
    json(&run_bookclerk(
        files,
        &[
            "--format",
            "json",
            "plugins",
            "install",
            "fxconfig",
            "--archive",
            archive.to_str().unwrap(),
            "--manifest",
            package.to_str().unwrap(),
            "--allow-unverified-publisher",
            "--approve-capabilities",
        ],
        &[],
    ));
}

/// The JSON a successful command printed.
fn json(output: &Output) -> serde_json::Value {
    assert!(output.status.success(), "{}", stderr(output));
    serde_json::from_str(&stdout(output)).expect("json output")
}

/// Runs `plugins config <args>` with JSON output and `input` on stdin.
fn config(files: &Path, args: &[&str], input: &str) -> Output {
    let mut child = bookclerk_command(files)
        .args(["--format", "json", "plugins", "config"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn bookclerk");
    // A command that reads no input may be gone already.
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    child.wait_with_output().expect("bookclerk output")
}

/// The sealed bytes stored for the fixture's `token`.
fn sealed_token(files: &Path) -> Vec<u8> {
    rusqlite::Connection::open(files.join("library.db"))
        .unwrap()
        .query_row(
            "SELECT ciphertext FROM encrypted_secrets \
             WHERE kind = 'plugin_instance' AND name = 'token'",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

#[test]
fn a_secret_is_saved_with_its_revision_or_not_at_all() {
    let files_dir = tempfile::tempdir().unwrap();
    let files = files_dir.path();
    write_config(files);
    stage_sqlite_plugin(files);
    let approved = run_bookclerk(files, &["plugins", "approve", "sqlite", "--yes"], &[]);
    assert!(approved.status.success(), "{}", stderr(&approved));
    let work = tempfile::tempdir().unwrap();
    install_fixture(files, work.path());

    let start = json(&config(files, &["get", "fxconfig"], ""));
    assert_eq!(start["secrets"]["token"], false);
    let revision = start["revision"].as_i64().unwrap();

    let set = ["set", "fxconfig", "token", "--secret"];
    let first = json(&config(files, &set, "first-value\n"));
    assert_eq!(first["revision"], revision + 1);
    let sealed = sealed_token(files);

    // A replaced value moves the revision, which restarts the plugin.
    let second = config(files, &set, "second-value\n");
    assert!(!stdout(&second).contains("second-value"));
    assert_eq!(json(&second)["revision"], revision + 2);
    let replaced = sealed_token(files);
    assert_ne!(replaced, sealed);

    // One byte over the limit: neither the revision nor the value changes.
    let long = config(files, &set, &"k".repeat(16 * 1024 + 1));
    assert!(!long.status.success(), "{}", stdout(&long));
    let kept = json(&config(files, &["get", "fxconfig"], ""));
    assert_eq!(kept["revision"], revision + 2);
    assert_eq!(kept["secrets"]["token"], true);
    assert_eq!(sealed_token(files), replaced);

    // A plain setting leaves the secret as it is.
    let plain = json(&config(files, &["set", "fxconfig", "bucket", "books"], ""));
    assert_eq!(plain["revision"], revision + 3);
    let unset = json(&config(files, &["unset", "fxconfig", "bucket"], ""));
    assert_eq!(unset["revision"], revision + 4);
    assert_eq!(sealed_token(files), replaced);
    let end = json(&config(files, &["get", "fxconfig"], ""));
    assert_eq!(end["secrets"]["token"], true);
    assert!(end["settings"].get("bucket").is_none());
}
