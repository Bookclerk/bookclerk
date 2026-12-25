//! A worker taken over by a crafted file against the host's handling of what
//! it leaves behind: shell scripts stand in for the worker.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use bookclerk_archive::Limits;

use crate::package_m4b::{package_in, PackageM4bRequest};
use crate::{Confinement, MediaError, MediaJob, MediaPool, MediaPoolConfig};

/// A pool whose worker is a shell script running `body`, with `$out` set to
/// the output path the job names.
fn pool_running(dir: &Path, body: &str) -> MediaPool {
    let script = dir.join("worker.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\njob=$(cat)\n\
             out=$(printf '%s' \"$job\" | sed 's/.*\"output\\(_dir\\)\\{{0,1\\}}\":\"\\([^\"]*\\)\".*/\\2/')\n{body}\n"
        ),
    )
    .expect("write worker");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    MediaPool::new(MediaPoolConfig {
        workers: 1,
        confinement: Confinement::Off,
        worker_bin: Some(script),
    })
}

/// An encode of `in.m4b` to `out/book.mp3` under `dir`.
fn encode(dir: &Path) -> (MediaJob, PathBuf) {
    let output = dir.join("out").join("book.mp3");
    let job = MediaJob::EncodeMp3 {
        input: dir.join("in.m4b"),
        output: output.clone(),
        lame: Box::default(),
        max_sample_rate: None,
        max_output_bytes: None,
    };
    (job, output)
}

/// A link left where the output belongs would make the host copy whatever it
/// points at (the encryption key) into the library.
#[tokio::test]
async fn an_output_that_is_a_link_is_refused_and_removed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let secret = dir.path().join("master.key");
    std::fs::write(&secret, b"secret").expect("secret");
    let pool = pool_running(
        dir.path(),
        &format!(
            "ln -s '{}' \"$out\"\nprintf '{{\"status\":\"ok\",\"result\":\"file\",\"output\":\"%s\"}}' \"$out\"",
            secret.display()
        ),
    );
    let (job, output) = encode(dir.path());
    let done = pool.run(job).await;
    assert!(done.is_err(), "a link is not an output: {done:?}");
    assert!(
        std::fs::symlink_metadata(&output).is_err(),
        "the link is gone"
    );
    assert_eq!(std::fs::read(&secret).expect("secret"), b"secret");
}

/// What is left in the folder the job was to write in.
fn left_in(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .expect("read dir")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

/// The good case, with the worker leaving something else behind.
#[tokio::test]
async fn only_the_output_leaves_the_workers_folder() {
    let dir = tempfile::tempdir().expect("tempdir");
    let pool = pool_running(
        dir.path(),
        "printf audio >\"$out\"\n: >\"$(dirname \"$out\")/extra\"\n\
         printf '{\"status\":\"ok\",\"result\":\"file\"}'",
    );
    let (job, output) = encode(dir.path());
    pool.run(job).await.expect("adopted");
    assert_eq!(std::fs::read(&output).expect("output"), b"audio");
    assert_eq!(left_in(&dir.path().join("out")), ["book.mp3"]);
}

/// Packaging used to take the finished file's path from the reply.
#[tokio::test]
async fn packaging_ignores_a_path_the_worker_names() {
    let dir = tempfile::tempdir().expect("tempdir");
    let secret = dir.path().join("master.key");
    std::fs::write(&secret, b"secret").expect("secret");
    let part = dir.path().join("a.mp3");
    std::fs::write(&part, b"part").expect("part");
    let pool = pool_running(
        dir.path(),
        &format!(
            "printf audio >\"$out\"\nprintf '{{\"status\":\"ok\",\"result\":\"file_with_chapters\",\"output\":\"{}\",\"chapters\":[]}}'",
            secret.display()
        ),
    );
    let output = dir.path().join("out").join("book.m4b");
    let done = package_in(
        &pool,
        PackageM4bRequest {
            parts: vec![part],
            output: output.clone(),
            chapter_titles: Vec::new(),
            keep_codec: false,
        },
    )
    .await
    .expect("packaged");
    assert_eq!(done.output, output);
    assert_eq!(std::fs::read(&output).expect("output"), b"audio");
}

/// An archive whose folder the worker turned into a link outside.
#[tokio::test]
async fn an_expansion_through_a_linked_folder_is_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let outside = dir.path().join("outside");
    std::fs::create_dir(&outside).expect("outside");
    std::fs::write(outside.join("one.mp3"), b"abc").expect("file");
    let mut report = bookclerk_archive::ExtractReport::new(bookclerk_archive::ArchiveFormat::Zip);
    report.written.push(bookclerk_archive::WrittenEntry {
        path: bookclerk_archive::EntryPath::admit("cd1/one.mp3").expect("path"),
        bytes: 3,
    });
    report.total_bytes = 3;
    let reply = serde_json::to_string(&crate::MediaJobReply::Ok(
        crate::MediaJobOutput::Extracted {
            report: Box::new(report),
        },
    ))
    .expect("reply");
    let pool = pool_running(
        dir.path(),
        &format!(
            "ln -s '{}' \"$out/cd1\"\nprintf '%s' '{reply}'",
            outside.display()
        ),
    );
    let done = pool
        .run(MediaJob::ExtractArchive {
            input: dir.path().join("book.zip"),
            output_dir: dir.path().join("out"),
            limits: Limits::UPLOAD_DEFAULTS,
        })
        .await;
    assert!(matches!(done, Err(MediaError::Archive(_))), "{done:?}");
    assert_eq!(
        std::fs::read(outside.join("one.mp3")).expect("kept"),
        b"abc"
    );
}

/// A worker that never ends its reply is stopped at the cap.
#[tokio::test]
async fn an_endless_reply_is_cut_off() {
    let dir = tempfile::tempdir().expect("tempdir");
    let pool = pool_running(dir.path(), "exec cat /dev/zero");
    let (job, _) = encode(dir.path());
    let err = pool.run(job).await.expect_err("too large");
    assert!(err.to_string().contains("larger than"), "{err}");
    assert!(left_in(&dir.path().join("out")).is_empty());
}

/// A worker that never answers holds its slot no longer than the deadline.
#[tokio::test]
async fn a_silent_worker_is_stopped_at_its_deadline() {
    let dir = tempfile::tempdir().expect("tempdir");
    let pool = pool_running(dir.path(), "exec sleep 600")
        .with_deadline(std::time::Duration::from_millis(200));
    let (job, _) = encode(dir.path());
    let err = pool.run(job).await.expect_err("too slow");
    assert!(err.to_string().contains("without a result"), "{err}");
    assert!(left_in(&dir.path().join("out")).is_empty());
}
