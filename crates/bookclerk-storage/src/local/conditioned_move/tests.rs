//! Conditioned moves through the storage guest's RPC adapter.

use bookclerk_plugin_sdk::PluginErrorCode;
use bytes::Bytes;
use sha2::{Digest, Sha256};

use crate::{
    bookclerk_meta_sidecar_key, guest, LocalFsBackend, MoveOptions, ObjectMeta, StorageBackend,
};

/// Writes a tagged body and captures the source condition an RPC client would send.
async fn put_tagged(
    backend: &LocalFsBackend,
    key: &str,
    body: &'static [u8],
    tag: &str,
) -> MoveOptions {
    let meta = ObjectMeta {
        title: Some(tag.into()),
        commit_token: Some(tag.into()),
        sha256_hex: Some(hex::encode(Sha256::digest(body))),
        ..ObjectMeta::default()
    };
    backend
        .put(key, Bytes::from_static(body), meta)
        .await
        .unwrap();
    let etag = backend.probe(key).await.unwrap().etag.unwrap();
    MoveOptions {
        if_source_match: Some(etag),
        no_overwrite: false,
    }
}

/// Verifies the bytes and the metadata exposed at one public object key.
async fn assert_tagged(backend: &LocalFsBackend, key: &str, body: &[u8], tag: &str) {
    assert_eq!(backend.get(key).await.unwrap().as_ref(), body);
    let probe = backend.probe(key).await.unwrap();
    assert_eq!(probe.meta.title.as_deref(), Some(tag));
    assert_eq!(probe.meta.commit_token.as_deref(), Some(tag));
    assert_eq!(
        probe.meta.sha256_hex,
        Some(hex::encode(Sha256::digest(body)))
    );
    assert_eq!(
        probe.meta.content_length,
        Some(u64::try_from(body.len()).unwrap())
    );
}

#[tokio::test]
async fn replaces_the_destination_body_and_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let backend = LocalFsBackend::new(dir.path().into())
        .unwrap()
        .with_fs_kind(crate::fs_kind::FsKind::Local);
    let options = put_tagged(&backend, "source", b"selected", "source metadata").await;
    put_tagged(&backend, "archive", b"prior", "old metadata").await;

    let moved = guest::move_object(&backend, "source", "archive", options)
        .await
        .unwrap();

    assert!(!moved.already_moved);
    assert!(!moved.atomic);
    assert_tagged(&backend, "archive", b"selected", "source metadata").await;
    assert!(!backend.exists("source").await.unwrap());
    assert!(!backend
        .exists(&bookclerk_meta_sidecar_key("source"))
        .await
        .unwrap());
}

#[cfg(any(
    target_os = "linux",
    target_os = "android",
    target_vendor = "apple",
    windows
))]
#[tokio::test]
async fn no_overwrite_preserves_the_winner_and_can_move_to_a_fresh_key() {
    let dir = tempfile::tempdir().unwrap();
    let backend = LocalFsBackend::new(dir.path().into())
        .unwrap()
        .with_fs_kind(crate::fs_kind::FsKind::Local);
    let mut options = put_tagged(&backend, "source", b"selected", "source metadata").await;
    options.no_overwrite = true;
    put_tagged(&backend, "archive", b"winner", "winner metadata").await;

    let error = guest::move_object(&backend, "source", "archive", options.clone())
        .await
        .unwrap_err();

    assert_eq!(error.code, PluginErrorCode::Conflict);
    assert_tagged(&backend, "archive", b"winner", "winner metadata").await;
    assert_tagged(&backend, "source", b"selected", "source metadata").await;
    let moved = guest::move_object(&backend, "source", "fresh/archive", options)
        .await
        .unwrap();
    assert!(!moved.already_moved);
    assert!(!moved.atomic);
    assert_tagged(&backend, "fresh/archive", b"selected", "source metadata").await;
    assert!(!backend.exists("source").await.unwrap());
    assert!(!backend
        .exists(&bookclerk_meta_sidecar_key("source"))
        .await
        .unwrap());
}

#[tokio::test]
async fn a_missing_source_and_unrelated_archive_is_a_conflict() {
    let dir = tempfile::tempdir().unwrap();
    let backend = LocalFsBackend::new(dir.path().into()).unwrap();
    let options = put_tagged(&backend, "source", b"selected", "source metadata").await;
    backend.delete("source").await.unwrap();
    put_tagged(&backend, "archive", b"unrelated", "other metadata").await;

    let error = guest::move_object(&backend, "source", "archive", options)
        .await
        .unwrap_err();

    assert_eq!(error.code, PluginErrorCode::Conflict);
    assert_tagged(&backend, "archive", b"unrelated", "other metadata").await;
    assert!(!backend.exists("source").await.unwrap());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_cross_device_archive_retains_the_source_and_preserves_a_later_archive_on_retry() {
    use std::{fs, os::unix::fs::MetadataExt, path::Path};

    // A single backend can span two local mounts. Only the two private test
    // directories beneath its root receive writes.
    let source_dir = tempfile::tempdir_in("/tmp").unwrap();
    let shm = Path::new("/dev/shm");
    if !shm.is_dir()
        || fs::metadata(shm).unwrap().dev() == fs::metadata(source_dir.path()).unwrap().dev()
    {
        eprintln!("cross-device fixture requires /dev/shm on a separate device");
        return;
    }
    let archive_dir = tempfile::tempdir_in(shm).unwrap();
    let root = Path::new("/");
    let src = source_dir.path().join("source");
    let dst = archive_dir.path().join("archive");
    let from = src.strip_prefix(root).unwrap().to_str().unwrap();
    let to = dst.strip_prefix(root).unwrap().to_str().unwrap();
    let backend = LocalFsBackend::new(root.into()).unwrap();
    let options = put_tagged(&backend, from, b"selected", "source metadata").await;

    let error = guest::move_object(&backend, from, to, options.clone())
        .await
        .unwrap_err();

    assert_eq!(error.code, PluginErrorCode::Conflict);
    assert!(
        error.message.to_ascii_lowercase().contains("retained"),
        "{error}"
    );
    assert_tagged(&backend, from, b"selected", "source metadata").await;
    assert_tagged(&backend, to, b"selected", "source metadata").await;

    let archive_inode = fs::metadata(&dst).unwrap().ino();
    let retry = guest::move_object(&backend, from, to, options.clone())
        .await
        .unwrap_err();
    assert_eq!(retry.code, PluginErrorCode::Conflict);
    assert_eq!(fs::metadata(&dst).unwrap().ino(), archive_inode);
    assert_tagged(&backend, from, b"selected", "source metadata").await;

    put_tagged(&backend, to, b"new body", "new metadata").await;
    let retry = guest::move_object(&backend, from, to, options)
        .await
        .unwrap_err();

    assert_eq!(retry.code, PluginErrorCode::Conflict);
    assert_tagged(&backend, to, b"new body", "new metadata").await;
    assert_tagged(&backend, from, b"selected", "source metadata").await;
}

#[cfg(unix)]
#[tokio::test(flavor = "current_thread")]
async fn a_blocked_source_open_keeps_the_tokio_worker_available() {
    use std::{fs::OpenOptions, process::Command, sync::mpsc, time::Duration};

    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("source");
    assert!(Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap()
        .success());
    let backend = LocalFsBackend::new(dir.path().into()).unwrap();
    let (release, wait) = mpsc::channel();
    let watchdog = bookclerk_config::task::thread(move || {
        let progressed = wait.recv_timeout(Duration::from_secs(5)).is_ok();
        // The writer stays open in the join handle until the move finishes,
        // even if the blocking worker has not reached the FIFO yet.
        let writer = OpenOptions::new()
            .read(true)
            .write(true)
            .open(fifo)
            .unwrap();
        (progressed, writer)
    });
    let options = MoveOptions {
        if_source_match: Some("select the FIFO".into()),
        no_overwrite: true,
    };
    // Poll the move first. An inline open parks this sole Tokio thread until
    // the watchdog deadline, so the second future cannot release the writer.
    let (result, ()) = tokio::join!(
        biased;
        guest::move_object(&backend, "source", "archive", options),
        async { let _ = release.send(()); }
    );
    let (progressed, _writer) = watchdog.join().unwrap();
    assert!(progressed, "the FIFO open blocked the Tokio worker");
    assert!(result.is_err());
}
