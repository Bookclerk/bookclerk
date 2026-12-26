//! A worker taken over by a crafted file against the host's handling of what
//! it leaves behind: shell scripts stand in for the worker.

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use bookclerk_archive::Limits;

use crate::package_m4b::{package_in, PackageM4bRequest};
use crate::{Confinement, FixupRequest, MediaError, MediaJob, MediaPool, MediaPoolConfig};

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
    let folder = output.parent().expect("parent");
    std::fs::create_dir(folder).expect("mkdir");
    std::fs::write(&output, b"earlier").expect("earlier");
    let done = pool.run(job).await;
    assert!(done.is_err(), "a link is not an output: {done:?}");
    assert_eq!(left_in(folder), ["book.mp3"], "the link is gone");
    // What the job was to replace is still the caller's.
    let kept = std::fs::symlink_metadata(&output).expect("kept");
    assert!(kept.is_file());
    assert_eq!(std::fs::read(&output).expect("kept"), b"earlier");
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

/// A worker's reply that it expanded one 3-byte file, `cd1/one.mp3`.
fn one_file_expanded() -> String {
    expanded(&["cd1/one.mp3"])
}

/// A worker's reply that it expanded a 3-byte file at each of `paths`.
fn expanded(paths: &[&str]) -> String {
    let mut report = bookclerk_archive::ExtractReport::new(bookclerk_archive::ArchiveFormat::Zip);
    for path in paths {
        report.written.push(bookclerk_archive::WrittenEntry {
            path: bookclerk_archive::EntryPath::admit(path).expect("path"),
            bytes: 3,
        });
        report.total_bytes += 3;
    }
    serde_json::to_string(&crate::MediaJobReply::Ok(
        crate::MediaJobOutput::Extracted {
            report: Box::new(report),
        },
    ))
    .expect("reply")
}

/// Folders whose names differ only in case are one folder on some file
/// systems (macOS and Windows by default) and two on others; both keep
/// every file.
#[tokio::test]
async fn folders_that_differ_only_in_case_are_both_kept() {
    let dir = tempfile::tempdir().expect("tempdir");
    let reply = expanded(&["Disc/one.mp3", "disc/two.mp3"]);
    let pool = pool_running(
        dir.path(),
        &format!(
            "mkdir -p \"$out/Disc\"\nmkdir -p \"$out/disc\"\n\
             printf abc >\"$out/Disc/one.mp3\"\nprintf abc >\"$out/disc/two.mp3\"\n\
             printf '%s' '{reply}'"
        ),
    );
    let out = dir.path().join("out");
    pool.run(MediaJob::ExtractArchive {
        input: dir.path().join("book.zip"),
        output_dir: out.clone(),
        limits: Limits::UPLOAD_DEFAULTS,
    })
    .await
    .expect("adopted");
    assert!(out.join("Disc/one.mp3").is_file());
    assert!(out.join("disc/two.mp3").is_file());
}

/// What a worker writes beside the files it reports is under no limit, so
/// none of it may reach the output.
#[tokio::test]
async fn an_expansion_keeps_only_the_reported_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    let reply = one_file_expanded();
    let pool = pool_running(
        dir.path(),
        &format!(
            "mkdir -p \"$out/cd1/more\"\nprintf abc >\"$out/cd1/one.mp3\"\n\
             printf hidden >\"$out/cd1/two.mp3\"\nprintf hidden >\"$out/cd1/more/three\"\n\
             ln -s / \"$out/cd1/root\"\nprintf '%s' '{reply}'"
        ),
    );
    let out = dir.path().join("out");
    pool.run(MediaJob::ExtractArchive {
        input: dir.path().join("book.zip"),
        output_dir: out.clone(),
        limits: Limits::UPLOAD_DEFAULTS,
    })
    .await
    .expect("adopted");
    assert_eq!(left_in(&out), ["cd1"]);
    assert_eq!(left_in(&out.join("cd1")), ["one.mp3"]);
    assert_eq!(
        std::fs::read(out.join("cd1/one.mp3")).expect("file"),
        b"abc"
    );
}

/// An archive whose folder the worker turned into a link outside.
#[tokio::test]
async fn an_expansion_through_a_linked_folder_is_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let outside = dir.path().join("outside");
    std::fs::create_dir(&outside).expect("outside");
    std::fs::write(outside.join("one.mp3"), b"abc").expect("file");
    let reply = one_file_expanded();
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

/// A fix-up of the file at `path` in place.
fn fixup(path: PathBuf) -> MediaJob {
    MediaJob::Fixup {
        request: Box::new(FixupRequest {
            input: path.clone(),
            output: path,
            title: "The Book".into(),
            author: None,
            narrator: None,
            cover: None,
            chapters: Vec::new(),
            replace_chapters: false,
            subtitle: None,
            publisher: None,
            year: None,
            genre: None,
            series: None,
            series_index: None,
            asin: None,
            isbn: None,
            description: None,
            language: None,
            tool: None,
            keep_album: false,
        }),
    }
}

/// A fix-up in place is asked for when there is no room for a second copy of
/// the audio: the worker gets the very file, in its own folder, not a job
/// that makes it copy one.
#[tokio::test]
async fn a_file_tagged_in_place_is_moved_and_never_copied() {
    let dir = tempfile::tempdir().expect("tempdir");
    let pool = pool_running(
        dir.path(),
        "case \"$job\" in *\"\\\"input\\\":\\\"$out\\\"\"*) ;; *) exit 1 ;; esac\n\
         printf ' tagged' >> \"$out\"\n\
         printf '{\"status\":\"ok\",\"result\":\"file\",\"output\":\"%s\"}' \"$out\"",
    );
    let folder = dir.path().join("out");
    std::fs::create_dir(&folder).expect("mkdir");
    let audio = folder.join("book.m4b");
    std::fs::write(&audio, "audio").expect("audio");
    let before = std::fs::metadata(&audio).expect("metadata").ino();
    pool.run(fixup(audio.clone())).await.expect("fixup");
    assert_eq!(
        std::fs::read_to_string(&audio).expect("read"),
        "audio tagged"
    );
    assert_eq!(std::fs::metadata(&audio).expect("metadata").ino(), before);
    assert_eq!(left_in(&folder), ["book.m4b"]);

    // It goes back when the job fails, never starts or is cancelled.
    let gone = tempfile::tempdir().expect("tempdir");
    let unstarted = pool_running(gone.path(), "exit 0");
    std::fs::remove_file(gone.path().join("worker.sh")).expect("remove");
    let done = unstarted.run(fixup(audio.clone())).await;
    assert!(done.is_err(), "no worker: {done:?}");
    assert_eq!(std::fs::metadata(&audio).expect("back").ino(), before);
    assert_eq!(left_in(&folder), ["book.m4b"]);

    let slow = tempfile::tempdir().expect("tempdir");
    let pool_slow = pool_running(slow.path(), "exec sleep 60");
    let cut = tokio::time::timeout(
        std::time::Duration::from_millis(300),
        pool_slow.run(fixup(audio.clone())),
    )
    .await;
    assert!(cut.is_err(), "still running");
    assert_eq!(std::fs::metadata(&audio).expect("back").ino(), before);
    assert_eq!(left_in(&folder), ["book.m4b"]);

    let missing = folder.join("missing.m4b");
    let done = pool.run(fixup(missing)).await;
    assert!(matches!(done, Err(MediaError::Io(_))), "{done:?}");
    assert_eq!(left_in(&folder), ["book.m4b"]);
}

/// The caller's file is never deleted because it could not go back.
#[test]
fn a_file_that_cannot_go_back_is_kept() {
    let dir = tempfile::tempdir().expect("tempdir");
    let audio = dir.path().join("book.m4b");
    std::fs::write(&audio, "audio").expect("audio");
    let (_, adoption) = crate::adopt::stage(fixup(audio.clone())).expect("stage");
    assert!(!audio.exists(), "moved to be edited");
    // A folder in its place refuses the move back.
    std::fs::create_dir(&audio).expect("mkdir");
    drop(adoption);
    let kept: Vec<PathBuf> = left_in(dir.path())
        .into_iter()
        .map(|name| dir.path().join(name).join("book.m4b"))
        .filter(|path| path.is_file())
        .collect();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(std::fs::read(&kept[0]).expect("kept"), b"audio");
}
