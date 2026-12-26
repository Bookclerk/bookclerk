//! Expands the `archive` files of a drained `fetchTitle` reply into parts.
//!
//! Some stores hand out an edition as a ZIP of MP3s. A storefront returns
//! that download as it is, with the `archive` role, and the host expands it
//! after the drain: in the confined media worker
//! ([`bookclerk_media::extract_archive`]), under the caps the host uses for
//! uploads lowered to what is left of the fetch's byte budget. The worker's
//! report is checked against the files on disk before any entry is used.
//! The audio entries, in entry-name order, take the archive's place among
//! the reply's parts; every other entry is ignored, and so is a video with
//! no audio track (a trailer) in a container that usually holds audio.

use std::path::{Path, PathBuf};

use bookclerk_archive::{ExtractReport, Limits, RefusalReason, StopReason};
use bookclerk_plugin_abi::{FetchedFileRole, PlainFetch as WireFetch};
use bookclerk_source::{PlainAudioPart, SourceFetch};

/// Extensions of archive entries taken as audio parts (lower case, no dot).
const AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "m4a", "m4b", "aac", "flac", "ogg", "opus", "wav", "wma", "mka", "mkv", "webm",
];

/// Room beside an archive's own size its expansion is first given, in
/// bytes: audio hardly compresses, so most archives need no more.
const EXPANSION_SLACK_BYTES: u64 = 16 * 1024 * 1024;

/// One `archive` file of a reply, waiting to be expanded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingArchive {
    /// The file's key in the reply.
    pub(crate) key: String,
    /// How many `part`s come before it in the reply, which is where its
    /// entries go among the fetch's parts.
    pub(crate) parts_before: usize,
}

/// The reply's `archive` files, in list order, with where each one's parts
/// go.
///
/// # Arguments
///
/// * `plain` - A validated reply.
///
/// # Returns
///
/// One entry per `archive` file.
pub(crate) fn pending_archives(plain: &WireFetch) -> Vec<PendingArchive> {
    let mut parts_before = 0usize;
    let mut pending = Vec::new();
    for file in &plain.files {
        match file.role {
            FetchedFileRole::Part => parts_before += 1,
            FetchedFileRole::Archive => pending.push(PendingArchive {
                key: file.key.clone(),
                parts_before,
            }),
            FetchedFileRole::Unspecified
            | FetchedFileRole::Whole
            | FetchedFileRole::Cover
            | FetchedFileRole::CatalogRecord
            | FetchedFileRole::Annotations
            | FetchedFileRole::CompanionPdf => {}
        }
    }
    pending
}

/// One archive to expand: the drained file and the empty folder its
/// entries go to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ArchiveJob {
    /// The archive's key in the reply.
    pub(crate) key: String,
    /// Where its parts go among the fetch's parts.
    pub(crate) parts_before: usize,
    /// The drained archive.
    pub(crate) input: PathBuf,
    /// The folder its entries are written to; emptied before the walk.
    pub(crate) output_dir: PathBuf,
}

/// Expands each archive with `extract` and puts its audio entries into
/// `fetch.parts` where the archive stood.
///
/// A fetch whose only audio is one archive holding a single M4B is the
/// whole book in one file (a store's ZIP around a chaptered M4B), so that
/// entry becomes `fetch.m4b_path` and keeps its own chapters.
///
/// # Arguments
///
/// * `fetch` - The host fetch mapped from the reply (archives left out).
/// * `jobs` - The reply's archives, in list order.
/// * `room` - Reserves room for this many bytes of all the expansions
///   together, or as much as there is, and answers the bytes they may write
///   (`None` when the fetch is not bounded). It is asked for about an
///   archive's own size, and for twice as much each time a walk runs out,
///   so an expansion does not hold room other acquires could use. Its second
///   argument is the total the last walk of this archive ran out of, `None`
///   before the first: an ask alone does not say the room is needed.
/// * `extract` - Runs one walk and returns its checked report: the confined
///   worker in production.
/// * `silent` - Whether an expanded file with an audio name holds no audio
///   track, as the tag reader sees it; such a file is left out.
///
/// # Errors
///
/// Returns a message when the room cannot be reserved, a folder cannot be
/// emptied, the walk fails or
/// stops early, an audio entry was refused (so the book would miss a part),
/// or an archive holds no audio entry.
pub(crate) async fn expand_archives<R, RoomFut, F, Fut, S, SilentFut>(
    fetch: &mut SourceFetch,
    jobs: Vec<ArchiveJob>,
    mut room: R,
    mut extract: F,
    mut silent: S,
) -> Result<(), String>
where
    R: FnMut(u64, Option<u64>) -> RoomFut,
    RoomFut: std::future::Future<Output = Result<Option<u64>, String>>,
    F: FnMut(PathBuf, PathBuf, Limits) -> Fut,
    Fut: std::future::Future<Output = Result<ExtractReport, String>>,
    S: FnMut(PathBuf) -> SilentFut,
    SilentFut: std::future::Future<Output = bool>,
{
    // Bytes the archives before this one were expanded to.
    let mut used = 0u64;
    let only_archives = fetch.parts.is_empty() && fetch.m4b_path.is_none();
    let mut expanded = Vec::with_capacity(jobs.len());
    for job in jobs {
        let failed = |err: &dyn std::fmt::Display| format!("archive `{}`: {err}", job.key);
        let size = std::fs::metadata(&job.input)
            .map_err(|err| failed(&err))?
            .len();
        let mut wanted = size.saturating_add(EXPANSION_SLACK_BYTES);
        let mut had = None;
        let report = loop {
            empty_dir(&job.output_dir).map_err(|err| failed(&err))?;
            let spent = had.map(|had: u64| used.saturating_add(had));
            let left = room(used.saturating_add(wanted), spent)
                .await
                .map_err(|err| failed(&err))?
                .map(|total| total.saturating_sub(used));
            let limits = match left {
                Some(bytes) => Limits::UPLOAD_DEFAULTS.with_total_at_most(bytes),
                None => Limits::UPLOAD_DEFAULTS,
            };
            let report = extract(job.input.clone(), job.output_dir.clone(), limits)
                .await
                .map_err(|err| failed(&err))?;
            // Walked again only while more room was given than last time.
            let grew = limits.max_total_bytes < Limits::UPLOAD_DEFAULTS.max_total_bytes
                && had.is_none_or(|had| limits.max_total_bytes > had);
            if report.stopped != Some(StopReason::TotalExceeded) || !grew {
                break report;
            }
            had = Some(limits.max_total_bytes);
            wanted = wanted.max(limits.max_total_bytes).saturating_mul(2);
        };
        if let Some(reason) = report.stopped {
            return Err(format!(
                "archive `{}` could not be expanded: {reason:?}",
                job.key
            ));
        }
        if let Some(entry) = report
            .refused
            .iter()
            .find(|entry| entry.reason != RefusalReason::SystemFile && is_audio_name(&entry.name))
        {
            return Err(format!(
                "archive `{}` could not expand audio entry `{}`: {:?}",
                job.key, entry.name, entry.reason
            ));
        }
        let written: u64 = report
            .written
            .iter()
            .fold(0u64, |total, entry| total.saturating_add(entry.bytes));
        used = used.saturating_add(written);
        let mut parts = Vec::new();
        for part in audio_parts(&report, &job.output_dir) {
            if silent(part.path.clone()).await {
                tracing::info!(
                    archive = %job.key,
                    file = %part.path.display(),
                    "an archive entry without an audio track is left out"
                );
            } else {
                parts.push(part);
            }
        }
        if parts.is_empty() {
            return Err(format!("archive `{}` holds no audio", job.key));
        }
        expanded.push((job.parts_before, parts));
    }
    if only_archives {
        if let [(_, parts)] = expanded.as_slice() {
            if let [part] = parts.as_slice() {
                if part
                    .path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("m4b"))
                {
                    fetch.m4b_path = Some(part.path.clone());
                    return Ok(());
                }
            }
        }
    }
    // From the last archive back, so each insertion point still counts only
    // the reply's own parts before it.
    for (at, parts) in expanded.into_iter().rev() {
        let at = at.min(fetch.parts.len());
        fetch.parts.splice(at..at, parts);
    }
    Ok(())
}

/// The report's audio entries as parts, in entry-name order.
///
/// # Arguments
///
/// * `report` - A checked report.
/// * `output_dir` - The folder the entries were written to.
///
/// # Returns
///
/// One part per written entry with an audio extension, titled by its file
/// name without the extension.
fn audio_parts(report: &ExtractReport, output_dir: &Path) -> Vec<PlainAudioPart> {
    let mut entries: Vec<_> = report
        .written
        .iter()
        .filter(|entry| is_audio_name(entry.path.as_str()))
        .collect();
    entries.sort_by(|a, b| a.path.as_str().cmp(b.path.as_str()));
    entries
        .into_iter()
        .map(|entry| {
            let path = entry
                .path
                .components()
                .fold(output_dir.to_path_buf(), |dir, part| dir.join(part));
            let title = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .map(str::to_string);
            PlainAudioPart {
                path,
                title,
                duration_ms: None,
            }
        })
        .collect()
}

/// Whether an entry name ends in an audio file extension.
fn is_audio_name(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| AUDIO_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

/// Removes `dir` and everything in it, if it exists, so a walk starts in
/// an empty folder (an earlier attempt may have expanded the same archive).
fn empty_dir(dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(dir) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_archive::fixtures::{zip_of, ZipEntry};
    use bookclerk_archive::DirSink;

    /// The walk in-process, as the worker runs it, for tests only.
    async fn in_process(
        input: PathBuf,
        output_dir: PathBuf,
        limits: Limits,
    ) -> Result<ExtractReport, String> {
        std::fs::create_dir_all(&output_dir).map_err(|e| e.to_string())?;
        let file = std::fs::File::open(&input).map_err(|e| e.to_string())?;
        let mut sink = DirSink::new(&output_dir);
        let report = bookclerk_archive::extract(std::io::BufReader::new(file), &limits, &mut sink)
            .map_err(|e| e.to_string())?;
        bookclerk_media::check_archive_report(&report, &output_dir, &limits)
            .map_err(|e| e.to_string())?;
        Ok(report)
    }

    /// Every file has audio.
    fn heard(_path: PathBuf) -> std::future::Ready<bool> {
        std::future::ready(false)
    }

    /// No bound.
    async fn unbounded(_bytes: u64, _spent: Option<u64>) -> Result<Option<u64>, String> {
        Ok(None)
    }

    /// At most `most` bytes, whatever is asked for.
    fn room_of(
        most: u64,
    ) -> impl FnMut(u64, Option<u64>) -> std::future::Ready<Result<Option<u64>, String>> {
        move |bytes, _| std::future::ready(Ok(Some(bytes.min(most))))
    }

    /// An archive that expands past its own size is walked again with
    /// twice the room, never asking for more than that.
    #[tokio::test]
    async fn a_well_compressed_archive_asks_for_more_room() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("zip");
        std::fs::write(&zip, b"0123456789").unwrap();
        let start = 10 + EXPANSION_SLACK_BYTES;
        let asked = std::cell::RefCell::new(Vec::new());
        let expand = |most: u64| {
            let (asked, zip, out) = (&asked, zip.clone(), dir.path().join("zip.unpacked"));
            async move {
                let job = ArchiveJob {
                    key: "zip".into(),
                    parts_before: 0,
                    input: zip,
                    output_dir: out,
                };
                expand_archives(
                    &mut fetch_with(&[]),
                    vec![job],
                    |bytes, spent| {
                        asked.borrow_mut().push((bytes, spent));
                        std::future::ready(Ok(Some(bytes.min(most))))
                    },
                    // Needs three times the first room.
                    |_, _, limits: Limits| async move {
                        let mut report = ExtractReport::new(bookclerk_archive::ArchiveFormat::Zip);
                        if limits.max_total_bytes < 3 * start {
                            report.stopped = Some(StopReason::TotalExceeded);
                        }
                        Ok(report)
                    },
                    heard,
                )
                .await
                .unwrap_err()
            }
        };
        // The walk that fits ends the loop (this report lists no audio).
        assert!(expand(u64::MAX).await.contains("holds no audio"));
        let asks = [
            (start, None),
            (2 * start, Some(start)),
            (4 * start, Some(2 * start)),
        ];
        assert_eq!(asked.take(), asks);
        // With no more room given it is not walked for ever.
        assert!(expand(2 * start).await.contains("could not be expanded"));
        assert_eq!(asked.take(), asks);
    }

    fn fetch_with(parts: &[&str]) -> SourceFetch {
        SourceFetch {
            parts: parts
                .iter()
                .map(|name| PlainAudioPart {
                    path: PathBuf::from(name),
                    title: None,
                    duration_ms: None,
                })
                .collect(),
            m4b_path: None,
            cover_path: None,
            chapters: Vec::new(),
            chapter_kind: bookclerk_source::ChapterKind::Tracks,
            companion_pdf: None,
            store_records: bookclerk_source::StoreRecords::default(),
            timeline_cut: Default::default(),
        }
    }

    fn write_zip(dir: &Path, name: &str, entries: &[(&str, &[u8])]) -> PathBuf {
        let entries: Vec<ZipEntry> = entries
            .iter()
            .map(|(name, bytes)| ZipEntry::Stored(name, bytes))
            .collect();
        let path = dir.join(name);
        std::fs::write(&path, zip_of(&entries)).unwrap();
        path
    }

    fn file(key: &str, role: FetchedFileRole) -> bookclerk_plugin_abi::FetchedStream {
        bookclerk_plugin_abi::FetchedStream {
            key: key.into(),
            role,
            content_type: None,
            title: None,
            duration_ms: None,
            size: None,
            start_offset: 0,
            body: bookclerk_plugin_abi::FetchBody::bytes(Vec::new()),
            validator: None,
        }
    }

    #[test]
    fn archives_are_placed_after_the_parts_before_them() {
        let plain = WireFetch {
            files: vec![
                file("part-1", FetchedFileRole::Part),
                file("zip-1", FetchedFileRole::Archive),
                file("cover", FetchedFileRole::Cover),
                file("part-2", FetchedFileRole::Part),
                file("zip-2", FetchedFileRole::Archive),
            ],
            ..WireFetch::default()
        };
        assert_eq!(
            pending_archives(&plain),
            vec![
                PendingArchive {
                    key: "zip-1".into(),
                    parts_before: 1
                },
                PendingArchive {
                    key: "zip-2".into(),
                    parts_before: 2
                },
            ]
        );
    }

    #[tokio::test]
    async fn audio_entries_take_the_archives_place_in_name_order() {
        let dir = tempfile::tempdir().unwrap();
        let first = write_zip(
            dir.path(),
            "zip-1",
            &[
                ("Book/02 Two.mp3", b"two"),
                ("Book/01 One.MP3", b"one"),
                ("Book/cover.jpg", b"jpg"),
                ("readme.txt", b"hi"),
            ],
        );
        let second = write_zip(dir.path(), "zip-2", &[("03 Three.mp3", b"three")]);
        let mut fetch = fetch_with(&["a.mp3", "b.mp3"]);
        let jobs = vec![
            ArchiveJob {
                key: "zip-1".into(),
                parts_before: 1,
                input: first,
                output_dir: dir.path().join("zip-1.unpacked"),
            },
            ArchiveJob {
                key: "zip-2".into(),
                parts_before: 2,
                input: second,
                output_dir: dir.path().join("zip-2.unpacked"),
            },
        ];
        expand_archives(&mut fetch, jobs, unbounded, in_process, heard)
            .await
            .unwrap();
        let names: Vec<_> = fetch
            .parts
            .iter()
            .map(|part| {
                part.title
                    .clone()
                    .unwrap_or_else(|| part.path.display().to_string())
            })
            .collect();
        assert_eq!(names, ["a.mp3", "01 One", "02 Two", "b.mp3", "03 Three"]);
        let one = &fetch.parts[1].path;
        assert!(one.starts_with(dir.path().join("zip-1.unpacked")));
        assert_eq!(std::fs::read(one).unwrap(), b"one");
    }

    /// A trailer beside the chapters is not a part, the book's one M4B is
    /// still the whole book beside one, and a trailer alone is no audio.
    #[tokio::test]
    async fn a_video_without_audio_is_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let is_trailer =
            |path: PathBuf| std::future::ready(path.extension().is_some_and(|ext| ext == "webm"));
        let expand = |name: &'static str, entries: &[(&str, &[u8])]| {
            let job = ArchiveJob {
                key: name.into(),
                parts_before: 0,
                input: write_zip(dir.path(), name, entries),
                output_dir: dir.path().join(format!("{name}.unpacked")),
            };
            async move {
                let mut fetch = fetch_with(&[]);
                expand_archives(&mut fetch, vec![job], unbounded, in_process, is_trailer)
                    .await
                    .map(|()| fetch)
            }
        };
        let trailer: (&str, &[u8]) = ("00 Trailer.webm", b"video");
        let fetch = expand("parts", &[trailer, ("01.mp3", b"1"), ("02.mp3", b"2")])
            .await
            .unwrap();
        let titles: Vec<_> = fetch.parts.iter().map(|p| p.title.as_deref()).collect();
        assert_eq!(titles, [Some("01"), Some("02")]);
        let fetch = expand("whole", &[trailer, ("Book.m4b", b"m4b")])
            .await
            .unwrap();
        assert!(fetch.m4b_path.is_some() && fetch.parts.is_empty());
        let err = expand("only", &[trailer]).await.unwrap_err();
        assert!(err.contains("holds no audio"), "{err}");
    }

    #[tokio::test]
    async fn an_archive_without_audio_or_over_budget_fails_the_fetch() {
        let dir = tempfile::tempdir().unwrap();
        let text = write_zip(dir.path(), "text", &[("notes.txt", b"hello")]);
        let job = |input: PathBuf| ArchiveJob {
            key: "zip".into(),
            parts_before: 0,
            input,
            output_dir: dir.path().join("zip.unpacked"),
        };
        let err = expand_archives(
            &mut fetch_with(&[]),
            vec![job(text)],
            unbounded,
            in_process,
            heard,
        )
        .await
        .unwrap_err();
        assert!(err.contains("holds no audio"), "{err}");

        let big = write_zip(dir.path(), "big", &[("01.mp3", &[7u8; 4096])]);
        let err = expand_archives(
            &mut fetch_with(&[]),
            vec![job(big)],
            room_of(100),
            in_process,
            heard,
        )
        .await
        .unwrap_err();
        assert!(err.contains("could not be expanded"), "{err}");
    }

    #[tokio::test]
    async fn a_refused_audio_entry_fails_the_fetch_but_bookkeeping_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let zip = write_zip(dir.path(), "zip", &[("01.mp3", b"one")]);
        let job = || ArchiveJob {
            key: "zip".into(),
            parts_before: 0,
            input: zip.clone(),
            output_dir: dir.path().join("zip.unpacked"),
        };
        // The walk wrote one part and refused these entries.
        let refusing = |refused: &'static [(&'static str, RefusalReason)]| {
            move |input: PathBuf, output_dir: PathBuf, limits: Limits| async move {
                let mut report = in_process(input, output_dir, limits).await?;
                for (name, reason) in refused {
                    report.refuse(name.as_bytes(), *reason);
                }
                Ok(report)
            }
        };

        let err = expand_archives(
            &mut fetch_with(&[]),
            vec![job()],
            unbounded,
            refusing(&[("02.MP3", RefusalReason::Corrupt)]),
            heard,
        )
        .await
        .unwrap_err();
        assert!(
            err.contains("could not expand audio entry `02.MP3`"),
            "{err}"
        );

        let mut fetch = fetch_with(&[]);
        expand_archives(
            &mut fetch,
            vec![job()],
            unbounded,
            refusing(&[
                ("__MACOSX/._02.mp3", RefusalReason::SystemFile),
                ("notes.txt", RefusalReason::Corrupt),
            ]),
            heard,
        )
        .await
        .unwrap();
        assert_eq!(fetch.parts.len(), 1);
    }

    #[tokio::test]
    async fn a_lone_m4b_in_the_only_archive_is_the_whole_book() {
        let dir = tempfile::tempdir().unwrap();
        let zip = write_zip(
            dir.path(),
            "zip",
            &[("Book.M4B", b"m4b"), ("cover.jpg", b"jpg")],
        );
        let job = |key: &str| ArchiveJob {
            key: key.into(),
            parts_before: 0,
            input: zip.clone(),
            output_dir: dir.path().join(format!("{key}.unpacked")),
        };
        let mut fetch = fetch_with(&[]);
        expand_archives(&mut fetch, vec![job("zip")], unbounded, in_process, heard)
            .await
            .unwrap();
        assert!(fetch.parts.is_empty());
        let whole = fetch.m4b_path.expect("whole book");
        assert_eq!(std::fs::read(whole).unwrap(), b"m4b");

        // Beside other parts it stays a part.
        let mut fetch = fetch_with(&["a.mp3"]);
        expand_archives(&mut fetch, vec![job("zip-2")], unbounded, in_process, heard)
            .await
            .unwrap();
        assert_eq!(fetch.parts.len(), 2);
        assert!(fetch.m4b_path.is_none());
    }

    #[tokio::test]
    async fn an_earlier_expansion_is_cleared_first() {
        let dir = tempfile::tempdir().unwrap();
        let zip = write_zip(dir.path(), "zip", &[("01.mp3", b"new")]);
        let out = dir.path().join("zip.unpacked");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("00.mp3"), b"old").unwrap();
        let mut fetch = fetch_with(&[]);
        let job = ArchiveJob {
            key: "zip".into(),
            parts_before: 0,
            input: zip,
            output_dir: out.clone(),
        };
        expand_archives(&mut fetch, vec![job], unbounded, in_process, heard)
            .await
            .unwrap();
        assert_eq!(fetch.parts.len(), 1);
        assert!(!out.join("00.mp3").exists());
    }
}
