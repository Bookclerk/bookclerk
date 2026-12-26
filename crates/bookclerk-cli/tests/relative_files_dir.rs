//! A relative `BOOKCLERK_FILES_DIR` names the folder the command runs in, for
//! the plugin guests it starts too.

// Test code: unwrap/expect are fine here.
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod common;

use std::path::Path;

use common::{bookclerk_command, stage_sqlite_plugin, stderr, write_config};

#[test]
fn a_command_that_starts_a_guest_takes_a_relative_folder() {
    let above = tempfile::tempdir().unwrap();
    let files = above.path().join("files");
    std::fs::create_dir(&files).unwrap();
    write_config(&files);
    stage_sqlite_plugin(&files);

    let run = |args: &[&str]| {
        let output = bookclerk_command(Path::new("./files"))
            .current_dir(above.path())
            .args(args)
            .output()
            .expect("spawn bookclerk");
        assert!(output.status.success(), "{args:?}: {}", stderr(&output));
    };
    run(&["plugins", "approve", "sqlite", "--yes"]);
    run(&["library", "list"]);
    assert!(files.join("library.db").is_file());
}
