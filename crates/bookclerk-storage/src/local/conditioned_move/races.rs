//! Deterministic interleavings at the private claim and archive boundaries.

use super::*;

#[test]
fn a_file_replaced_at_claim_time_is_restored_without_touching_a_new_upload() {
    let root = tempfile::tempdir().unwrap();
    let recovery = tempfile::tempdir_in(root.path()).unwrap();
    let src = root.path().join("book");
    fs::write(&src, b"expected").unwrap();
    let selected = PinnedFile::open(&src).unwrap();
    let mut claim = Claim::new(&src, &selected, recovery.path()).unwrap();
    selected.verify_unchanged(FsKind::Local).unwrap();

    let next = root.path().join("new-file");
    fs::write(&next, b"replacement").unwrap();
    fs::rename(next, &src).unwrap();
    assert!(matches!(
        claim.claim_and_verify(),
        Err(StorageError::Conflict(_))
    ));
    fs::write(&src, b"arrived after claim").unwrap();
    let conflict = claim.restore().unwrap_err().to_string();

    assert!(
        conflict.contains(&claim.saved.display().to_string()),
        "{conflict}"
    );
    assert_eq!(fs::read(&claim.saved).unwrap(), b"replacement");
    assert_eq!(fs::read(&src).unwrap(), b"arrived after claim");
}

#[test]
fn replacing_the_archive_after_the_kernel_move_restores_selected_bytes_on_collision() {
    let root = tempfile::tempdir().unwrap();
    let recovery = tempfile::tempdir_in(root.path()).unwrap();
    let src = root.path().join("book");
    let dest = root.path().join("archived-book");
    fs::write(&src, b"chosen").unwrap();
    let selected = PinnedFile::open(&src).unwrap();
    let mut claim = Claim::new(&src, &selected, recovery.path()).unwrap();
    claim.take(FsKind::Local).unwrap();
    claim.publish(&dest, false).unwrap();

    let replacement = root.path().join("another");
    fs::write(&replacement, b"latest").unwrap();
    fs::rename(replacement, &dest).unwrap();
    fs::write(&src, b"new upload").unwrap();
    assert!(matches!(
        selected.verify_name(&dest),
        Err(StorageError::Conflict(_))
    ));
    assert!(claim.restore().is_err());
    assert_eq!(fs::read(&claim.saved).unwrap(), b"chosen");
    assert_eq!(fs::read(src).unwrap(), b"new upload");
    assert_eq!(fs::read(dest).unwrap(), b"latest");
}

#[test]
fn a_restored_source_can_be_archived_without_spending_its_pre_rename_signature() {
    let root = tempfile::tempdir().unwrap();
    let recovery = tempfile::tempdir_in(root.path()).unwrap();
    let src = root.path().join("book");
    let src_meta = root.path().join("book.meta");
    let dest = root.path().join("archive");
    let dst_meta = root.path().join("archive.meta");
    fs::write(&src, b"story").unwrap();
    fs::write(&src_meta, br#"{"title":"Original"}"#).unwrap();
    let mut selection = Selection {
        body: PinnedFile::open(&src).unwrap(),
        sidecar: Some(PinnedFile::open(&src_meta).unwrap()),
    };
    for (path, pinned) in [
        (&src, &selection.body),
        (&src_meta, selection.sidecar.as_ref().unwrap()),
    ] {
        let mut claim = Claim::new(path, pinned, recovery.path()).unwrap();
        claim.take(FsKind::Local).unwrap();
        claim.restore().unwrap();
    }
    selection.refresh_after_restore(&src, &src_meta).unwrap();
    let result = archive_and_retain(&selection, &src, &dest, &dst_meta, FsKind::Local).unwrap_err();
    assert!(
        matches!(result, StorageError::Conflict(reason) if reason.contains("Archived at") && reason.contains("Source retained"))
    );
    assert_eq!(fs::read(&src).unwrap(), fs::read(&dest).unwrap());
    assert_eq!(
        serde_json::from_slice::<ObjectMeta>(&fs::read(&dst_meta).unwrap())
            .unwrap()
            .title
            .as_deref(),
        Some("Original")
    );

    let replacement = root.path().join("replacement");
    fs::write(&replacement, b"other").unwrap();
    fs::rename(replacement, &src).unwrap();
    assert!(matches!(
        selection.refresh_after_restore(&src, &src_meta),
        Err(StorageError::Conflict(_))
    ));
}

#[test]
fn copying_pinned_metadata_preserves_a_concurrent_replacement_at_the_source() {
    let root = tempfile::tempdir().unwrap();
    let src = root.path().join("book");
    let src_meta = root.path().join("book.meta");
    let dest = root.path().join("archive");
    let dst_meta = root.path().join("archive.meta");
    fs::write(&src, b"body").unwrap();
    fs::write(&src_meta, br#"{"title":"Original"}"#).unwrap();
    let selection = Selection {
        body: PinnedFile::open(&src).unwrap(),
        sidecar: Some(PinnedFile::open(&src_meta).unwrap()),
    };
    let replacement = root.path().join("replacement");
    fs::write(&replacement, br#"{"title":"New upload"}"#).unwrap();
    fs::rename(replacement, &src_meta).unwrap();

    let result = archive_and_retain(&selection, &src, &dest, &dst_meta, FsKind::Local).unwrap_err();
    assert!(matches!(result, StorageError::Conflict(message) if message.contains("Archived at")));
    assert_eq!(fs::read(src).unwrap(), b"body");
    assert_eq!(fs::read(src_meta).unwrap(), br#"{"title":"New upload"}"#);
    let archived: ObjectMeta = serde_json::from_slice(&fs::read(dst_meta).unwrap()).unwrap();
    assert_eq!(archived.title.as_deref(), Some("Original"));
    assert_eq!(
        archived.sha256_hex,
        Some(hex::encode(Sha256::digest(b"body")))
    );
}

#[test]
fn archive_verification_detects_a_same_size_replacement_of_either_published_file() {
    let root = tempfile::tempdir().unwrap();
    let src = root.path().join("book");
    let dest = root.path().join("archive");
    let dst_meta = root.path().join("archive.meta");
    fs::write(&src, b"source").unwrap();
    for path in [&dest, &dst_meta] {
        let mut body = archive_temp(root.path()).unwrap();
        body.write_all(b"chosen").unwrap();
        let body = publish_copy(body, &dest).unwrap();
        let mut meta = archive_temp(root.path()).unwrap();
        meta.write_all(b"chosen").unwrap();
        let meta = publish_copy(meta, &dst_meta).unwrap();
        let replacement = root.path().join("other");
        fs::write(&replacement, b"latest").unwrap();
        fs::rename(replacement, path).unwrap();

        let result = report_archive(&body, &dest, &meta, &dst_meta, &src).unwrap_err();
        assert!(matches!(result, StorageError::Conflict(reason) if reason.contains("replaced")));
        assert_eq!(fs::read(&src).unwrap(), b"source");
        assert_eq!(fs::read(path).unwrap(), b"latest");
        fs::remove_file(&dest).unwrap();
        fs::remove_file(&dst_meta).unwrap();
    }
}

#[test]
fn a_filesystem_with_only_exclusive_create_can_publish_verified_bytes_once() {
    let root = tempfile::tempdir().unwrap();
    let dest = root.path().join("archive");
    let mut stage = archive_temp(root.path()).unwrap();
    stage.write_all(b"archived").unwrap();
    let pinned = PinnedFile::from_file(stage.as_file().try_clone().unwrap()).unwrap();
    let published = copy_to_vacant_name(&pinned, &dest).unwrap();
    published.verify_name(&dest).unwrap();
    assert_eq!(fs::read(&dest).unwrap(), b"archived");
    assert!(matches!(
        copy_to_vacant_name(&pinned, &dest),
        Err(StorageError::Conflict(_))
    ));
}

#[test]
fn a_malformed_or_contradictory_sidecar_cannot_publish_an_archive() {
    let root = tempfile::tempdir().unwrap();
    let src = root.path().join("book");
    let src_meta = root.path().join("book.meta");
    let dest = root.path().join("archive");
    let dst_meta = root.path().join("archive.meta");
    fs::write(&src, b"selected").unwrap();
    for data in [
        b"invalid JSON".as_slice(),
        br#"{"sha256Hex":"wrong","sha256_hex":"wrong"}"#,
    ] {
        fs::write(&src_meta, data).unwrap();
        let selection = Selection {
            body: PinnedFile::open(&src).unwrap(),
            sidecar: Some(PinnedFile::open(&src_meta).unwrap()),
        };
        let err =
            archive_and_retain(&selection, &src, &dest, &dst_meta, FsKind::Local).unwrap_err();
        assert!(matches!(err, StorageError::Integrity(_)), "{err}");
        assert!(!dest.exists());
        assert!(!dst_meta.exists());
        assert_eq!(fs::read(&src).unwrap(), b"selected");
        assert_eq!(fs::read(&src_meta).unwrap(), data);
    }
}
