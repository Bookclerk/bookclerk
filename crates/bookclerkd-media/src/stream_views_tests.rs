//! Tests for the stream view cache and its ranged answers.

use axum::body::to_bytes;

use super::*;

/// A two-track MP4 stored under `root` at `key`, with its bytes.
fn stored(root: &Path, key: &str) -> Vec<u8> {
    let path = root.join(key);
    bookclerk_mp4::fixture::ProgressiveFixture::with_generated_samples(4)
        .with_more_audio(vec![vec![7; 6]; 2])
        .write(&path)
        .expect("fixture");
    std::fs::read(&path).expect("read")
}

/// Points the media pool at this process (no worker binary in unit tests).
fn in_process_pool() {
    bookclerk_media::replace_pool(bookclerk_media::MediaPool::new(
        bookclerk_media::MediaPoolConfig {
            confinement: bookclerk_media::Confinement::Off,
            ..bookclerk_media::MediaPoolConfig::default()
        },
    ));
}

/// The whole view as a player would read it.
async fn whole(response: Response) -> Vec<u8> {
    to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body")
        .to_vec()
}

#[tokio::test]
async fn a_view_is_built_once_kept_and_served_in_ranges() {
    in_process_pool();
    let files = tempfile::tempdir().expect("files");
    let root = tempfile::tempdir().expect("root");
    let bytes = stored(root.path(), "book.m4b");
    let backend = bookclerk_storage::LocalFsBackend::new(root.path().to_path_buf()).expect("local");
    let size = stored_size(&backend, "book.m4b").await.expect("size");
    let key = ViewKey {
        destination: "local",
        key: "book.m4b",
        files_digest: "d1",
        track: 2,
    };
    let view = view_of(files.path(), &backend, key, size)
        .await
        .expect("view");
    let again = view_of(files.path(), &backend, key, size)
        .await
        .expect("kept");
    assert_eq!(view, again, "the second request reads the kept entry");
    let entries = std::fs::read_dir(cache_dir(files.path()))
        .expect("cache")
        .count();
    assert_eq!(entries, 1, "no scratch files are left behind");

    let content = HeaderValue::from_static("audio/mp4");
    let full = serve_view(&backend, "book.m4b", &view, None, content.clone()).await;
    assert_eq!(full.status(), StatusCode::OK);
    let full = whole(full).await;
    assert_eq!(u64::try_from(full.len()).expect("len"), view.len());
    // The media part is the stored file's range, byte for byte.
    let header_len = usize::try_from(view.header_len).expect("len");
    let start = usize::try_from(view.range.source_start).expect("start");
    assert_eq!(
        &full[header_len..],
        &bytes[start..start + full.len() - header_len]
    );
    let view_file = files.path().join("view.m4b");
    std::fs::write(&view_file, &full).expect("write");
    let kept = bookclerk_mp4::parse_mp4(&view_file).expect("a playable file");
    assert_eq!(kept.audio.track_id, Some(2));
    assert!(kept.more_audio.is_empty());

    // A range across the header's end reads both parts.
    let from = view.header_len - 3;
    let range = HeaderValue::from_str(&format!("bytes={from}-{}", from + 9)).expect("range");
    let part = serve_view(&backend, "book.m4b", &view, Some(&range), content.clone()).await;
    assert_eq!(part.status(), StatusCode::PARTIAL_CONTENT);
    let from = usize::try_from(from).expect("from");
    assert_eq!(whole(part).await, full[from..from + 10]);
    // A range wholly in the media never opens the header.
    let tail = HeaderValue::from_static("bytes=-4");
    let part = serve_view(&backend, "book.m4b", &view, Some(&tail), content.clone()).await;
    assert_eq!(whole(part).await, full[full.len() - 4..]);
    let past = HeaderValue::from_str(&format!("bytes={}-", view.len())).expect("range");
    let refused = serve_view(&backend, "book.m4b", &view, Some(&past), content.clone()).await;
    assert_eq!(refused.status(), StatusCode::RANGE_NOT_SATISFIABLE);

    // The media worker reads the same bytes, in ranges of its own.
    let source = ViewFile {
        view: view.clone(),
        stored: StoredFile {
            backend: Box::new(
                bookclerk_storage::LocalFsBackend::new(root.path().to_path_buf()).expect("local"),
            ),
            key: "book.m4b".into(),
        },
    };
    let read = |offset: u64, len: u64| source.read_range(ByteSpan { offset, len });
    assert_eq!(read(0, view.len()).await.expect("whole"), full);
    let across = view.header_len - 3;
    let at = usize::try_from(across).expect("at");
    assert_eq!(read(across, 10).await.expect("across"), full[at..at + 10]);
    assert_eq!(read(0, 4).await.expect("header"), full[..4]);
    let last = read(view.len() - 4, 4).await.expect("media");
    assert_eq!(last, full[full.len() - 4..]);
    assert!(read(view.len() - 4, 5).await.is_err(), "past the end");
    assert!(read(u64::MAX, 2).await.is_err(), "an offset that overflows");

    // A view found before the cache was trimmed still serves its header
    // (on Windows, the entry cannot be removed while it is open).
    let _ = std::fs::remove_file(&view.path);
    let after = serve_view(&backend, "book.m4b", &view, None, content).await;
    assert_eq!(after.status(), StatusCode::OK);
    assert_eq!(whole(after).await, full);
}

#[tokio::test]
async fn a_changed_file_or_track_gets_its_own_entry() {
    in_process_pool();
    let files = tempfile::tempdir().expect("files");
    let root = tempfile::tempdir().expect("root");
    stored(root.path(), "book.m4b");
    let backend = bookclerk_storage::LocalFsBackend::new(root.path().to_path_buf()).expect("local");
    let size = stored_size(&backend, "book.m4b").await.expect("size");
    let base = ViewKey {
        destination: "local",
        key: "book.m4b",
        files_digest: "d1",
        track: 1,
    };
    let first = view_of(files.path(), &backend, base, size)
        .await
        .expect("view");
    let other_track = view_of(files.path(), &backend, ViewKey { track: 2, ..base }, size)
        .await
        .expect("view");
    let new_rows = view_of(
        files.path(),
        &backend,
        ViewKey {
            files_digest: "d2",
            ..base
        },
        size,
    )
    .await
    .expect("view");
    assert_ne!(first.path, other_track.path);
    assert_ne!(first.path, new_rows.path);
    assert!(
        view_of(files.path(), &backend, ViewKey { track: 9, ..base }, size)
            .await
            .is_err(),
        "no such track"
    );
}

#[test]
fn a_corrupt_entry_is_dropped_and_trim_keeps_the_newest() {
    let dir = tempfile::tempdir().expect("dir");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let short = dir.path().join("a.view");
    std::fs::write(&short, [0u8; 10]).expect("write");
    assert!(rt.block_on(read_entry(&short, 100)).is_none());
    assert!(!short.exists(), "a short entry is removed");
    let outside = dir.path().join("b.view");
    let mut entry = 90u64.to_be_bytes().to_vec();
    entry.extend_from_slice(&20u64.to_be_bytes());
    entry.extend_from_slice(b"header");
    std::fs::write(&outside, &entry).expect("write");
    assert!(
        rt.block_on(read_entry(&outside, 100)).is_none(),
        "the range runs past the file"
    );

    let old = dir.path().join("old.view");
    let new = dir.path().join("new.view");
    std::fs::write(&old, [0u8; 64]).expect("write");
    std::fs::File::options()
        .write(true)
        .open(&old)
        .and_then(|f| f.set_modified(SystemTime::UNIX_EPOCH))
        .expect("age");
    std::fs::write(&new, [0u8; 64]).expect("write");
    std::fs::write(dir.path().join(".staged.view"), [0u8; 64]).expect("write");
    trim(dir.path(), 100, &new);
    assert!(!old.exists(), "the oldest goes first");
    assert!(new.exists());
    assert!(
        dir.path().join(".staged.view").exists(),
        "temporary files stay"
    );
}
