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

/// A local backend in a fresh directory, treated as a local file system.
fn local_backend(dir: &tempfile::TempDir) -> LocalFsBackend {
    LocalFsBackend::new(dir.path().into())
        .unwrap()
        .with_fs_kind(crate::fs_kind::FsKind::Local)
}

#[tokio::test]
async fn a_conditioned_delete_removes_the_listed_body_and_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let backend = local_backend(&dir);
    assert!(backend.capabilities().delete_if_match);
    assert!(backend.capabilities().conditioned_move);
    let listed = put_tagged(&backend, "drop/a.m4b", b"listed", "listed")
        .await
        .if_source_match
        .unwrap();

    backend
        .delete_if_match("drop/a.m4b", &listed)
        .await
        .unwrap();

    assert!(!backend.exists("drop/a.m4b").await.unwrap());
    assert!(!backend
        .exists(&bookclerk_meta_sidecar_key("drop/a.m4b"))
        .await
        .unwrap());
    // No claim folder is left beside the deleted file.
    let left: Vec<_> = std::fs::read_dir(dir.path().join("drop"))
        .unwrap()
        .collect();
    assert!(left.is_empty(), "{left:?}");
    // Deleting it again finds nothing to delete.
    backend
        .delete_if_match("drop/a.m4b", &listed)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_conditioned_delete_keeps_a_file_that_replaced_the_listed_one() {
    let dir = tempfile::tempdir().unwrap();
    let backend = local_backend(&dir);
    let listed = put_tagged(&backend, "drop/a.m4b", b"listed", "listed")
        .await
        .if_source_match
        .unwrap();
    // A writer replaces the file between the listing and the delete.
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    put_tagged(&backend, "drop/a.m4b", b"replacement!", "replacement").await;

    let err = backend
        .delete_if_match("drop/a.m4b", &listed)
        .await
        .unwrap_err();

    assert!(matches!(err, crate::StorageError::Conflict(_)), "{err}");
    assert_tagged(&backend, "drop/a.m4b", b"replacement!", "replacement").await;
}

#[tokio::test]
async fn a_conditioned_delete_on_a_network_share_checks_the_pinned_file() {
    let dir = tempfile::tempdir().unwrap();
    let backend = local_backend(&dir);
    put_tagged(&backend, "a", b"listed", "listed").await;
    assert!(backend.delete_if_match("a", "").await.is_err());

    let share = LocalFsBackend::new(dir.path().into())
        .unwrap()
        .with_fs_kind(crate::fs_kind::FsKind::Remote);
    let listed = share.probe("a").await.unwrap().etag.unwrap();
    let err = share
        .delete_if_match("a", &format!("{listed}-stale"))
        .await
        .unwrap_err();
    assert!(matches!(err, crate::StorageError::Conflict(_)), "{err}");
    assert_tagged(&backend, "a", b"listed", "listed").await;

    share.delete_if_match("a", &listed).await.unwrap();
    assert!(!backend.exists("a").await.unwrap());
    assert!(!dir
        .path()
        .join(crate::bookclerk_meta_sidecar_key("a"))
        .exists());
}

#[tokio::test]
async fn a_conditioned_delete_removes_a_file_without_metadata_on_disk_and_share() {
    let dir = tempfile::tempdir().unwrap();
    let backend = local_backend(&dir);
    let share = LocalFsBackend::new(dir.path().into())
        .unwrap()
        .with_fs_kind(crate::fs_kind::FsKind::Remote);
    for (target, key) in [(&backend, "plain"), (&share, "shared")] {
        std::fs::write(dir.path().join(key), b"dropped").unwrap();
        let listed = target.probe(key).await.unwrap().etag.unwrap();
        target.delete_if_match(key, &listed).await.unwrap();
        assert!(!dir.path().join(key).exists(), "{key}");
        // A second delete finds nothing to remove.
        target.delete_if_match(key, &listed).await.unwrap();
    }
    let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
    assert!(left.is_empty(), "{left:?}");
}

#[tokio::test]
async fn a_conditioned_delete_keeps_the_body_when_its_metadata_is_replaced_mid_delete() {
    let dir = tempfile::tempdir().unwrap();
    let backend = local_backend(&dir);
    let listed = put_tagged(&backend, "a", b"listed", "listed")
        .await
        .if_source_match
        .unwrap();
    let sidecar = dir.path().join(bookclerk_meta_sidecar_key("a"));
    let err = super::delete_racing(&backend, "a", &listed, || {
        let staged = dir.path().join("staged-meta");
        std::fs::write(&staged, b"{}").unwrap();
        std::fs::rename(&staged, &sidecar).unwrap();
    })
    .unwrap_err();
    assert!(matches!(err, crate::StorageError::Conflict(_)), "{err}");
    // The body never moved, so it still carries its listed identity.
    assert_eq!(backend.probe("a").await.unwrap().etag.unwrap(), listed);
    assert_eq!(std::fs::read(&sidecar).unwrap(), b"{}");
    assert!(!std::fs::read_dir(dir.path()).unwrap().any(|entry| entry
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with(crate::list_index::MOVE_SCRATCH_PREFIX)));
}

#[tokio::test]
async fn a_conditioned_delete_keeps_a_file_that_gains_metadata_mid_delete() {
    let dir = tempfile::tempdir().unwrap();
    let share = LocalFsBackend::new(dir.path().into())
        .unwrap()
        .with_fs_kind(crate::fs_kind::FsKind::Remote);
    for (target, key) in [(&local_backend(&dir), "disk"), (&share, "share")] {
        std::fs::write(dir.path().join(key), b"dropped").unwrap();
        let listed = target.probe(key).await.unwrap().etag.unwrap();
        let sidecar = dir.path().join(bookclerk_meta_sidecar_key(key));
        let err = super::delete_racing(target, key, &listed, || {
            std::fs::write(&sidecar, b"{}").unwrap();
        })
        .unwrap_err();
        assert!(
            matches!(err, crate::StorageError::Conflict(_)),
            "{key}: {err}"
        );
        assert_eq!(std::fs::read(dir.path().join(key)).unwrap(), b"dropped");
        assert!(sidecar.exists(), "{key}");
    }
}

#[tokio::test]
async fn a_conditioned_delete_through_the_guest_adapter_keeps_a_changed_file() {
    let dir = tempfile::tempdir().unwrap();
    let backend = local_backend(&dir);
    let listed = put_tagged(&backend, "k", b"one", "one")
        .await
        .if_source_match
        .unwrap();
    let features = guest::storage_features(backend.capabilities());
    assert!(features.iter().any(|f| f == "storage.deleteIfMatch"));
    assert!(features.iter().any(|f| f == "storage.conditionedMove"));
    let err = backend
        .delete_if_match("k", &format!("{listed}-other"))
        .await
        .map_err(guest::plugin_error)
        .unwrap_err();
    assert_eq!(err.code, PluginErrorCode::Conflict);
    assert!(backend.exists("k").await.unwrap());
}
