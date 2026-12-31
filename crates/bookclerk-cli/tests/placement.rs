//! `bookclerk nodes label` and `bookclerk plugins deploy` write placement
//! intent; a placed instance refuses hand-written enable/disable until
//! `--manual` hands it back.

// Test code: unwrap/expect and plain casts are fine here.
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod common;

use std::path::{Path, PathBuf};

use common::{run_bookclerk, stage_sqlite_plugin, stderr, stdout, write_config};

/// Writes a native fixture plugin archive and its package JSON.
fn fixture_package(dir: &Path) -> (PathBuf, PathBuf) {
    let stage = dir.join("stage");
    std::fs::create_dir_all(&stage).unwrap();
    std::fs::write(
        stage.join("plugin.toml"),
        "api_version = 3\nid = \"fxplace\"\nversion = \"0.1.0\"\nruntime = \"native\"\n\
         command = \"./guest\"\nentrypoints = [\"cli\"]\n\n[capabilities.network]\n\
         mode = \"deny\"\n\n[vars]\n\n[secrets]\n\n[[settings]]\nkey = \"signing_key\"\n\
         type = \"secret\"\ngenerated = true\n",
    )
    .unwrap();
    std::fs::write(stage.join("guest"), "#!/bin/sh\necho ok\n").unwrap();
    let archive = dir.join("fxplace.tar.gz");
    let status = std::process::Command::new("tar")
        .arg("-czf")
        .arg(&archive)
        .arg("-C")
        .arg(&stage)
        .args(["plugin.toml", "guest"])
        .status()
        .expect("tar");
    assert!(status.success());
    let package = dir.join("fxplace.json");
    std::fs::write(
        &package,
        serde_json::to_vec_pretty(&serde_json::json!({
            "schema_version": 1,
            "api_version": 3,
            "kind": "integration",
            "id": "fxplace",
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
fn deploy_places_an_instance_and_manual_hands_it_back() {
    let files_dir = tempfile::tempdir().unwrap();
    let files = files_dir.path();
    write_config(files);
    stage_sqlite_plugin(files);
    let approved = run_bookclerk(files, &["plugins", "approve", "sqlite", "--yes"], &[]);
    assert!(approved.status.success(), "{}", stderr(&approved));
    let work = tempfile::tempdir().unwrap();
    let (archive, package) = fixture_package(work.path());
    json(&run_bookclerk(
        files,
        &[
            "--format",
            "json",
            "plugins",
            "install",
            "fxplace",
            "--archive",
            archive.to_str().unwrap(),
            "--manifest",
            package.to_str().unwrap(),
            "--allow-unverified-publisher",
            "--approve-capabilities",
        ],
        &[],
    ));

    // This node is registered with its target; no daemon runs, so it is not
    // live and nothing qualifies yet.
    let nodes = json(&run_bookclerk(
        files,
        &["--format", "json", "nodes", "list"],
        &[],
    ));
    let rows = nodes["nodes"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["this_node"], true);
    assert_eq!(rows[0]["live"], false);
    assert_eq!(
        rows[0]["target"],
        bookclerk_plugin_catalog::host_bookclerk_target()
    );
    assert!(rows[0]["status"].is_null(), "no daemon heartbeat yet");
    assert_eq!(rows[0]["runtime"]["cpu_budget_percent"], 80);
    let budget = json(&run_bookclerk(
        files,
        &[
            "--format",
            "json",
            "nodes",
            "set",
            "--cpu-budget",
            "50",
            "--memory-budget",
            "40",
            "--drain",
        ],
        &[],
    ));
    assert_eq!(budget["runtime"]["cpu_budget_percent"], 50);
    assert_eq!(budget["runtime"]["memory_budget_percent"], 40);
    assert_eq!(budget["runtime"]["schedulable"], false);
    let out_of_range = run_bookclerk(files, &["nodes", "set", "--cpu-budget", "0"], &[]);
    assert!(!out_of_range.status.success(), "budgets are 1-100");
    assert!(budget["runtime"].get("cache_budget_bytes").is_none());
    let cache = json(&run_bookclerk(
        files,
        &[
            "--format",
            "json",
            "nodes",
            "set",
            "--cache-budget",
            "33554432",
        ],
        &[],
    ));
    assert_eq!(cache["runtime"]["cache_budget_bytes"], 33_554_432);
    let tiny = run_bookclerk(files, &["nodes", "set", "--cache-budget", "1024"], &[]);
    assert!(!tiny.status.success(), "cache budgets are 16 MiB to 1 TiB");
    let cleared = json(&run_bookclerk(
        files,
        &["--format", "json", "nodes", "set", "--library-cache-budget"],
        &[],
    ));
    assert!(cleared["runtime"].get("cache_budget_bytes").is_none());
    assert_eq!(cleared["runtime"]["gpu"], true, "on unless turned off");
    let no_gpu = json(&run_bookclerk(
        files,
        &["--format", "json", "nodes", "set", "--gpu", "off"],
        &[],
    ));
    assert_eq!(no_gpu["runtime"]["gpu"], false);
    let text = run_bookclerk(files, &["nodes", "set", "--gpu", "on"], &[]);
    assert!(
        String::from_utf8_lossy(&text.stdout).contains("graphics card on"),
        "{text:?}"
    );
    let unknown = run_bookclerk(files, &["nodes", "set", "--gpu", "maybe"], &[]);
    assert!(!unknown.status.success(), "the switch is on or off");
    let unviewed = json(&run_bookclerk(
        files,
        &["--format", "json", "config", "get", "cache.unviewed_days"],
        &[],
    ));
    assert_eq!(unviewed["value"], "90");
    assert!(unviewed["revision"].is_null(), "defaults until written");
    let set = json(&run_bookclerk(
        files,
        &[
            "--format",
            "json",
            "config",
            "set",
            "cache.budget_bytes",
            "536870912",
        ],
        &[],
    ));
    assert_eq!(set["value"], "536870912");
    let read_back = json(&run_bookclerk(
        files,
        &["--format", "json", "config", "get", "cache.budget_bytes"],
        &[],
    ));
    assert_eq!(read_back["value"], "536870912");
    assert_eq!(read_back["revision"], set["revision"]);
    let refused = run_bookclerk(files, &["config", "set", "cache.unviewed_days", "0"], &[]);
    assert!(!refused.status.success(), "unviewed_days is 1-3650");
    let bad = run_bookclerk(files, &["nodes", "label", "--add", "NAS"], &[]);
    assert!(!bad.status.success(), "labels are lowercase");
    let reserved = run_bookclerk(files, &["nodes", "label", "--add", "node=x"], &[]);
    assert!(
        !reserved.status.success(),
        "implicit label names are reserved"
    );
    let labelled = json(&run_bookclerk(
        files,
        &[
            "--format", "json", "nodes", "label", "--add", "nas", "--add", "zone=eu",
        ],
        &[],
    ));
    assert_eq!(labelled["labels"], serde_json::json!(["nas", "zone=eu"]));

    let placed = json(&run_bookclerk(
        files,
        &[
            "--format",
            "json",
            "plugins",
            "deploy",
            "fxplace",
            "--replicas",
            "2",
            "--on",
            "nas",
        ],
        &[],
    ));
    assert_eq!(placed["placement"]["replicas"], 2);
    assert_eq!(
        placed["placement"]["constraints"],
        serde_json::json!(["nas"])
    );
    assert_eq!(placed["placement"]["revision"], 1);
    assert_eq!(placed["eligible_nodes"], serde_json::json!([]));
    let again = json(&run_bookclerk(
        files,
        &[
            "--format",
            "json",
            "plugins",
            "deploy",
            "fxplace",
            "--replicas",
            "1",
        ],
        &[],
    ));
    assert_eq!(
        again["placement"]["revision"], 2,
        "deploy replaces in place"
    );

    let refused = run_bookclerk(files, &["plugins", "deploy", "fxplace"], &[]);
    assert!(!refused.status.success());
    assert!(
        stderr(&refused).contains("placed by the scheduler"),
        "{}",
        stderr(&refused)
    );
    let listed = run_bookclerk(
        files,
        &[
            "--format",
            "json",
            "plugins",
            "instances",
            "list",
            "--plugin",
            "fxplace",
        ],
        &[],
    );
    assert!(listed.status.success(), "{}", stderr(&listed));
    assert!(
        stdout(&listed).contains("\"placement\""),
        "{}",
        stdout(&listed)
    );

    let manual = json(&run_bookclerk(
        files,
        &[
            "--format", "json", "plugins", "deploy", "fxplace", "--manual",
        ],
        &[],
    ));
    assert_eq!(manual["deleted"], true);
    let deployed = run_bookclerk(files, &["plugins", "deploy", "fxplace"], &[]);
    assert!(deployed.status.success(), "{}", stderr(&deployed));

    let cleared = json(&run_bookclerk(
        files,
        &["--format", "json", "nodes", "label", "--remove", "nas"],
        &[],
    ));
    assert_eq!(cleared["labels"], serde_json::json!(["zone=eu"]));

    // The library makes this secret: it is never typed in, only forgotten.
    let config = |args: &[&str]| {
        let mut all = vec!["plugins", "config"];
        all.extend_from_slice(args);
        run_bookclerk(files, &all, &[])
    };
    let shown = config(&["get", "fxplace"]);
    assert!(
        stdout(&shown).contains("signing_key = <secret made by the library>"),
        "{}",
        stdout(&shown)
    );
    let typed = config(&["set", "fxplace", "signing_key", "--secret"]);
    assert!(!typed.status.success(), "{}", stdout(&typed));
    let forgotten = config(&["unset", "fxplace", "signing_key"]);
    assert!(forgotten.status.success(), "{}", stderr(&forgotten));
    assert!(
        stdout(&forgotten).contains("makes a new one"),
        "{}",
        stdout(&forgotten)
    );
}

/// `plugins instances create --node` makes a node-local instance (H-2):
/// owned by a registered node; an unknown node is refused.
#[test]
fn a_node_local_instance_names_its_node() {
    let files_dir = tempfile::tempdir().unwrap();
    let files = files_dir.path();
    write_config(files);
    stage_sqlite_plugin(files);
    let approved = run_bookclerk(files, &["plugins", "approve", "sqlite", "--yes"], &[]);
    assert!(approved.status.success(), "{}", stderr(&approved));
    let work = tempfile::tempdir().unwrap();
    let (archive, package) = fixture_package(work.path());
    json(&run_bookclerk(
        files,
        &[
            "--format",
            "json",
            "plugins",
            "install",
            "fxplace",
            "--archive",
            archive.to_str().unwrap(),
            "--manifest",
            package.to_str().unwrap(),
            "--allow-unverified-publisher",
            "--approve-capabilities",
        ],
        &[],
    ));
    let nodes = json(&run_bookclerk(
        files,
        &["--format", "json", "nodes", "list"],
        &[],
    ));
    let node = nodes["nodes"][0]["node_id"].as_str().unwrap().to_string();

    let unknown = run_bookclerk(
        files,
        &[
            "plugins",
            "instances",
            "create",
            "fxplace",
            "--node",
            "no-such-node",
        ],
        &[],
    );
    assert!(!unknown.status.success(), "{}", stdout(&unknown));

    let local = json(&run_bookclerk(
        files,
        &[
            "--format",
            "json",
            "plugins",
            "instances",
            "create",
            "fxplace",
            "--name",
            "here",
            "--node",
            &node,
        ],
        &[],
    ));
    assert_eq!(local["owner_node_id"], node.as_str());
    let shared = json(&run_bookclerk(
        files,
        &[
            "--format",
            "json",
            "plugins",
            "instances",
            "create",
            "fxplace",
        ],
        &[],
    ));
    assert!(shared["owner_node_id"].is_null());
}
