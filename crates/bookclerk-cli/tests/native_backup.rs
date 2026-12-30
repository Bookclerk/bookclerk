//! `bookclerk export native` and `import native` through the real binary and
//! the jailed sqlite guest: the archive's `library.db` is a whole copy of a
//! library whose latest writes are still in its write-ahead log. Also
//! `bookclerk db restore`, which puts a recovery point back over the library
//! and the plugin databases captured with it.

// Test code: unwrap/expect are fine here.
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod common;

use std::fs;
use std::path::Path;

use common::{run_bookclerk, stage_sqlite_plugin, stderr, write_config};

/// Runs `bookclerk` with `args`, which must succeed.
fn run(files: &Path, args: &[&str]) {
    let output = run_bookclerk(files, args, &[]);
    assert!(
        output.status.success(),
        "bookclerk {args:?}: {}",
        stderr(&output)
    );
}

/// The retention setting `library.db` in `files` holds, read by the binary.
fn retention(files: &Path) -> String {
    let output = run_bookclerk(files, &["config", "get", "events.retention_days"], &[]);
    assert!(output.status.success(), "{}", stderr(&output));
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

#[test]
fn an_export_holds_writes_still_in_the_write_ahead_log() {
    let dir = tempfile::tempdir().unwrap();
    let files = dir.path().join("files");
    fs::create_dir(&files).unwrap();
    write_config(&files);
    stage_sqlite_plugin(&files);
    run(&files, &["plugins", "approve", "sqlite", "--yes"]);
    let first = retention(&files);

    // Another process holds the library open, as bookclerkd would, and has
    // written what only the log has yet. Its read keeps the log from being
    // folded into the file.
    let held = rusqlite::Connection::open(files.join("library.db")).unwrap();
    held.execute_batch(
        "PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;
         INSERT INTO plugin_databases
             (plugin_id, binding, adapter_plugin_key, backend_kind, unit_ref, created_at)
         VALUES ('p', 'NOTES', 'k', 'sqlite', '/x/NOTES.db', '2026-01-01T00:00:00Z');
         BEGIN; SELECT COUNT(*) FROM plugin_databases;",
    )
    .unwrap();
    assert!(fs::metadata(files.join("library.db-wal")).unwrap().len() > 0);

    let archive = dir.path().join("backup.tar.gz");
    run(
        &files,
        &["export", "native", "--path", archive.to_str().unwrap()],
    );
    drop(held);
    let scratch: Vec<_> = fs::read_dir(files.join("backups")).unwrap().collect();
    assert!(scratch.is_empty(), "the copy must not stay: {scratch:?}");

    let restored = dir.path().join("restored");
    fs::create_dir(&restored).unwrap();
    run(
        &restored,
        &["import", "native", "--from", archive.to_str().unwrap()],
    );
    {
        let copy = rusqlite::Connection::open(restored.join("library.db")).unwrap();
        let check: String = copy
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .unwrap();
        assert_eq!(check, "ok");
        let unit: (String, String) = copy
            .query_row(
                "SELECT unit_ref, created_at FROM plugin_databases",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(unit, ("/x/NOTES.db".into(), "2026-01-01T00:00:00Z".into()));
    }

    // The copy opens as a library of its own.
    stage_sqlite_plugin(&restored);
    fs::copy(files.join("master.key"), restored.join("master.key")).unwrap();
    run(&restored, &["plugins", "approve", "sqlite", "--yes"]);
    assert_eq!(retention(&restored), first);
}

/// Ctrl-C ends an export to a pipe nobody reads, which opening it would
/// otherwise wait on for good.
#[cfg(unix)]
#[test]
fn ctrl_c_ends_an_export_to_a_pipe_without_a_reader() {
    use std::process::Command;
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().unwrap();
    let files = dir.path().join("files");
    fs::create_dir(&files).unwrap();
    write_config(&files);
    let pipe = dir.path().join("pipe");
    let made = Command::new("mkfifo").arg(&pipe).status().unwrap();
    assert!(made.success());
    let mut export = common::bookclerk_command(&files)
        .args(["export", "native", "--path", pipe.to_str().unwrap()])
        .spawn()
        .unwrap();
    // Long enough to be waiting for a reader by then.
    std::thread::sleep(Duration::from_secs(2));
    assert!(export.try_wait().unwrap().is_none(), "it did not wait");
    let interrupted = Command::new("kill")
        .args(["-INT", &export.id().to_string()])
        .status()
        .unwrap();
    assert!(interrupted.success());
    let started = Instant::now();
    let status = loop {
        if let Some(status) = export.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() > Duration::from_secs(30) {
            export.kill().unwrap();
            panic!("Ctrl-C did not end the export");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(!status.success());
}

/// `--path /dev/stdout` gives the archive and nothing else, to a file as well
/// as to a pipe; the summary goes to stderr.
#[cfg(unix)]
#[test]
fn an_export_to_stdout_is_only_the_archive() {
    use std::process::Stdio;

    let dir = tempfile::tempdir().unwrap();
    let files = dir.path().join("files");
    fs::create_dir(&files).unwrap();
    write_config(&files);
    let archive = dir.path().join("backup.tar.gz");
    for to_file in [true, false] {
        let mut export = common::bookclerk_command(&files);
        export.args(["export", "native", "--path", "/dev/stdout"]);
        if to_file {
            export.stdout(Stdio::from(fs::File::create(&archive).unwrap()));
        }
        let output = export.output().unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        assert!(stderr(&output).contains("exported"), "{}", stderr(&output));
        if !to_file {
            fs::write(&archive, &output.stdout).unwrap();
        }
        // Reads the stream to its end, and refuses anything after it.
        let whole = std::process::Command::new("gzip")
            .arg("-t")
            .arg(&archive)
            .output()
            .unwrap();
        assert!(whole.status.success(), "{}", stderr(&whole));
        assert!(whole.stderr.is_empty(), "{}", stderr(&whole));
    }
}

/// The JSON `bookclerk --format json` prints for `args`, which must succeed.
fn run_json(files: &Path, args: &[&str]) -> serde_json::Value {
    let mut all = vec!["--format", "json"];
    all.extend_from_slice(args);
    let output = run_bookclerk(files, &all, &[]);
    assert!(
        output.status.success(),
        "bookclerk {args:?}: {}",
        stderr(&output)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

/// The folders archives were unpacked into and that are still there.
fn unpacked(files: &Path) -> Vec<String> {
    fs::read_dir(files.join("backups"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".unpack-"))
        .collect()
}

/// Creates the database of a plugin's binding at `path`, holding the table
/// `ddl` creates, as the database plugin does for the plugin's first use.
#[tokio::main(flavor = "current_thread")]
async fn plugin_database(path: &Path, ddl: &str) {
    use sea_orm::ConnectionTrait;

    let db = bookclerk_plugin_database_sqlite::sqlite::open(path)
        .await
        .unwrap();
    bookclerk_library::apply_binding_bootstrap(&db)
        .await
        .unwrap();
    db.execute_unprepared(ddl).await.unwrap();
    // The record of the table that backups read its definition from.
    for record in bookclerk_plugin_abi::catalog_companions(ddl) {
        db.execute_unprepared(&record).await.unwrap();
    }
    db.close().await.unwrap();
}

/// `db restore` takes a recovery point by id, by the time it was made or as
/// an archive, and puts back the library and the plugin databases captured
/// with it. What is no recovery point changes nothing.
#[test]
fn a_restore_puts_back_the_library_and_its_plugin_databases() {
    let dir = tempfile::tempdir().unwrap();
    let files = dir.path().join("files");
    fs::create_dir(&files).unwrap();
    write_config(&files);
    stage_sqlite_plugin(&files);
    run(&files, &["plugins", "approve", "sqlite", "--yes"]);
    let set = |days: &str| run(&files, &["config", "set", "events.retention_days", days]);
    // The value is the first line; where it is stored follows.
    let days = || retention(&files).lines().next().unwrap().to_owned();
    set("41");

    // A plugin's own database, registered as its binding.
    let notes = files
        .join("plugin-databases")
        .join("notes")
        .join("NOTES.db");
    fs::create_dir_all(notes.parent().unwrap()).unwrap();
    plugin_database(&notes, "CREATE TABLE notes (body TEXT NOT NULL)");
    let write_note = |text: &str| {
        let db = rusqlite::Connection::open(&notes).unwrap();
        db.execute("DELETE FROM notes", []).unwrap();
        db.execute("INSERT INTO notes (body) VALUES (?1)", [text])
            .unwrap();
    };
    let note = || -> String {
        rusqlite::Connection::open(&notes)
            .unwrap()
            .query_row("SELECT body FROM notes", [], |row| row.get(0))
            .unwrap()
    };
    write_note("before");
    let adapter =
        bookclerk_plugin_catalog::PluginKey::platform("bookclerk-plugin-database-sqlite", "sqlite")
            .unwrap();
    rusqlite::Connection::open(files.join("library.db"))
        .unwrap()
        .execute(
            "INSERT INTO plugin_databases
                 (plugin_id, binding, adapter_plugin_key, backend_kind, unit_ref, created_at)
             VALUES ('notes', 'NOTES', ?1, 'sqlite', ?2, '2026-01-01T00:00:00Z')",
            [adapter.canonical(), notes.to_str().unwrap()],
        )
        .unwrap();

    let archive = dir.path().join("point.tar.gz");
    let made = run_json(
        &files,
        &[
            "db",
            "backup",
            "create",
            "--include-plugin-databases",
            "--path",
            archive.to_str().unwrap(),
        ],
    );
    let id = made["id"].as_str().unwrap().to_owned();
    let listed = run_json(&files, &["db", "backup", "list"]);
    assert_eq!(listed.as_array().unwrap().len(), 1, "{listed}");
    let created_at = listed[0]["created_at"].as_str().unwrap().to_owned();

    for from in [id.as_str(), created_at.as_str(), archive.to_str().unwrap()] {
        set("77");
        write_note("after");
        let restored = run_json(&files, &["db", "restore", "--from", from]);
        assert_eq!(restored["recovery_point"], id.as_str(), "{restored}");
        assert_eq!(restored["units"], 2, "the library and NOTES: {restored}");
        assert_eq!(days(), "41", "restored from {from}");
        assert_eq!(note(), "before", "restored from {from}");
        assert_eq!(unpacked(&files), Vec::<String>::new());
    }

    // Nothing to restore, and an archive cut short.
    set("77");
    write_note("after");
    let short = dir.path().join("short.tar.gz");
    let whole = fs::read(&archive).unwrap();
    fs::write(&short, &whole[..whole.len() / 2]).unwrap();
    for from in ["2001-01-01", short.to_str().unwrap()] {
        let output = run_bookclerk(&files, &["db", "restore", "--from", from], &[]);
        assert!(!output.status.success(), "{from} was restored");
        assert_eq!(days(), "77", "{from}");
        assert_eq!(note(), "after", "{from}");
        assert_eq!(unpacked(&files), Vec::<String>::new(), "{from}");
    }
}
