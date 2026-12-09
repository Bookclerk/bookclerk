//! `finish_install_files` in a process of its own: it stops every plugin
//! guest the process started, which would stop the guests other tests run.

use bookclerk_demo_seed::finish_install_files;

#[tokio::test]
async fn finishing_with_no_guest_running_clears_the_wal_index() {
    let root = tempfile::tempdir().unwrap();
    let files = root.path().join("files");
    std::fs::create_dir_all(&files).unwrap();
    std::fs::write(files.join("library.db"), b"db").unwrap();
    // What the SQLite guest leaves when its last connection closes.
    std::fs::write(files.join("library.db-wal"), b"").unwrap();
    std::fs::write(files.join("library.db-shm"), vec![0u8; 32 * 1024]).unwrap();

    finish_install_files(
        &files,
        &files.join("cache"),
        std::time::Duration::from_secs(1),
    )
    .await
    .unwrap();

    assert!(files.join("library.db").exists());
    assert!(!files.join("library.db-wal").exists());
    assert!(!files.join("library.db-shm").exists());
}
