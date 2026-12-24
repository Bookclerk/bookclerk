//! The unit of work handed to a media worker process.
//!
//! One [`MediaJob`] is one codec operation. The job carries every path it will
//! touch, which lets the worker build its own filesystem allowlist before doing
//! anything: the jail is derived from the request rather than configured
//! separately, so a job can never be granted more than it declared.

use std::path::{Path, PathBuf};

use bookclerk_config::LameConfig;
use serde::{Deserialize, Serialize};

use crate::chapter_align::ChapterAlignOptions;
use crate::error::Result;
use crate::metadata::FixupRequest;
use crate::opus_enc::OpusEncodeOptions;
use crate::package_m4b::PackageM4bRequest;
use crate::MediaOutcome;
use bookclerk_mp4::TrimRange;

/// A single codec operation.
///
/// These are the CPU-bound paths that decode or encode attacker-influenced
/// audio through LAME, FDK-AAC and libopus, all of which are C libraries.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum MediaJob {
    /// Re-encode audio to MP3 via Symphonia and LAME.
    EncodeMp3 {
        /// Absolute path of the source audio to re-encode.
        input: PathBuf,
        /// Absolute path where the MP3 should be written.
        output: PathBuf,
        /// LAME encoder knobs for this encode.
        lame: Box<LameConfig>,
        /// Optional ceiling for output sample rate in Hz (`None` = leave source).
        max_sample_rate: Option<u32>,
        /// Hard cap on bytes written to `output`. `None` does not cap the file.
        #[serde(default)]
        max_output_bytes: Option<u64>,
    },
    /// Encode audio to Ogg Opus via Symphonia and libopus.
    EncodeOpus {
        /// Absolute path of the source audio to encode.
        input: PathBuf,
        /// Absolute path where the `.opus` file should be written.
        output: PathBuf,
        /// Bitrate and channel choice.
        options: OpusEncodeOptions,
        /// Hard cap on bytes written to `output`. `None` does not cap the file.
        #[serde(default)]
        max_output_bytes: Option<u64>,
    },
    /// Copy or trim a progressive M4B/M4A into a new file.
    RemuxTrimmed {
        /// Absolute path of the source M4B/M4A.
        input: PathBuf,
        /// Absolute path where the remuxed file should be written.
        output: PathBuf,
        /// Inclusive start / exclusive end window in milliseconds.
        trim: TrimRange,
    },
    /// Copy one audio stream of a progressive MP4 into a file of its own.
    KeepStream {
        /// Absolute path of the source MP4.
        input: PathBuf,
        /// Absolute path where the single-stream M4B is written.
        output: PathBuf,
        /// The `tkhd` id of the audio track to keep (the tag reader's
        /// `track_ref`).
        track: u32,
    },
    /// Build the single-stream view of one audio track of a stored MP4
    /// (`bookclerk_mp4::stream_view`): the header a player reads before
    /// one byte range of the stored file.
    StreamView {
        /// Absolute path of a file holding the stored file's `ftyp` box
        /// followed by its `moov` box, as the host read them.
        input: PathBuf,
        /// Absolute path where the view's header is written.
        output: PathBuf,
        /// The `tkhd` id of the audio track the view keeps.
        track: u32,
    },
    /// Write metadata tags, cover art, and chapters.
    Fixup {
        /// Fix-up request payload (boxed for enum size).
        request: Box<FixupRequest>,
    },
    /// Package ordered audio parts into one M4B.
    PackageM4b {
        /// Packaging request payload (boxed for enum size).
        request: Box<PackageM4bRequest>,
    },
    /// Snap chapter starts to spoken-title onsets by local waveform analysis.
    AlignChapters {
        /// Absolute path of the audio file to analyse.
        path: PathBuf,
        /// Chapter titles paired with start offsets in milliseconds.
        chapters: Vec<(String, u64)>,
        /// Waveform-alignment tuning (window sizes, thresholds).
        options: ChapterAlignOptions,
    },
    /// Expand an uploaded ZIP or tar archive into an empty folder under
    /// caps ([`bookclerk_archive::extract`]).
    ExtractArchive {
        /// Absolute path of the archive.
        input: PathBuf,
        /// Absolute path of the empty folder the files go into.
        output_dir: PathBuf,
        /// The caps for this archive.
        limits: bookclerk_archive::Limits,
    },
}

/// What a finished job produced.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum MediaJobOutput {
    /// A single written file.
    File {
        /// Path to the written media file.
        output: PathBuf,
    },
    /// A written file plus the chapter list that was muxed into it.
    FileWithChapters {
        /// Path to the written media file.
        output: PathBuf,
        /// Chapter titles paired with start offsets in milliseconds.
        chapters: Vec<(String, u64)>,
        /// The audio track read from a single input, by its container's id
        /// ([`crate::PackagedM4b::track`]).
        #[serde(default)]
        track: Option<u32>,
    },
    /// Adjusted chapter starts; writes nothing.
    Chapters {
        /// Chapter titles paired with start offsets in milliseconds.
        chapters: Vec<(String, u64)>,
    },
    /// A single-stream view's header, written to `output`, and the range
    /// of the stored file that follows it.
    StreamView {
        /// Path to the written header.
        output: PathBuf,
        /// Where the view's media begins in the stored file.
        source_start: u64,
        /// How many bytes of the stored file follow the header.
        source_len: u64,
    },
    /// What an archive expansion wrote and refused.
    Extracted {
        /// The walk's report; the host re-checks it before trusting it.
        report: Box<bookclerk_archive::ExtractReport>,
    },
}

impl MediaJobOutput {
    /// The written file, when this job produced one.
    #[must_use]
    pub fn output(&self) -> Option<&Path> {
        match self {
            Self::File { output }
            | Self::FileWithChapters { output, .. }
            | Self::StreamView { output, .. } => Some(output),
            Self::Chapters { .. } | Self::Extracted { .. } => None,
        }
    }

    /// The audio track packaging read from a single part, when it said.
    #[must_use]
    pub fn packaged_track(&self) -> Option<u32> {
        match self {
            Self::FileWithChapters { track, .. } => *track,
            Self::File { .. }
            | Self::Chapters { .. }
            | Self::StreamView { .. }
            | Self::Extracted { .. } => None,
        }
    }

    /// The chapter list, when this job produced one.
    #[must_use]
    pub fn chapters(&self) -> Option<&[(String, u64)]> {
        match self {
            Self::FileWithChapters { chapters, .. } | Self::Chapters { chapters } => Some(chapters),
            Self::File { .. } | Self::StreamView { .. } | Self::Extracted { .. } => None,
        }
    }
}

impl MediaJob {
    /// Paths the job reads but must not modify.
    ///
    /// These become the worker's read allowlist verbatim. Symbolic links are
    /// granted at their resolved target, because that is the inode the kernel
    /// checks — declaring a link inside the cache directory therefore grants
    /// whatever it points at. The host builds these paths from its own cache
    /// and output roots, so nothing untrusted chooses them.
    #[must_use]
    pub fn read_paths(&self) -> Vec<PathBuf> {
        match self {
            Self::EncodeMp3 { input, .. }
            | Self::EncodeOpus { input, .. }
            | Self::RemuxTrimmed { input, .. }
            | Self::KeepStream { input, .. }
            | Self::StreamView { input, .. } => {
                vec![input.clone()]
            }
            Self::Fixup { request } => {
                let mut paths = vec![request.input.clone()];
                paths.extend(request.cover.clone());
                paths
            }
            Self::PackageM4b { request } => request.parts.clone(),
            Self::AlignChapters { path, .. } => vec![path.clone()],
            Self::ExtractArchive { input, .. } => vec![input.clone()],
        }
    }

    /// Directories the job writes into.
    ///
    /// Directories rather than files, because the codecs stage output through
    /// temporary files alongside the destination and Landlock rules apply to a
    /// path and everything beneath it.
    #[must_use]
    pub fn write_dirs(&self) -> Vec<PathBuf> {
        if let Self::ExtractArchive { output_dir, .. } = self {
            return vec![output_dir.clone()];
        }
        let output = match self {
            Self::EncodeMp3 { output, .. }
            | Self::EncodeOpus { output, .. }
            | Self::RemuxTrimmed { output, .. }
            | Self::KeepStream { output, .. }
            | Self::StreamView { output, .. } => Some(output),
            Self::Fixup { request } => Some(&request.output),
            Self::PackageM4b { request } => Some(&request.output),
            Self::AlignChapters { .. } | Self::ExtractArchive { .. } => None,
        };
        output
            .and_then(|path| path.parent())
            .map(|parent| vec![parent.to_path_buf()])
            .unwrap_or_default()
    }

    /// Short label for logs and error messages.
    #[must_use]
    pub fn label(&self) -> &'static str {
        match self {
            Self::EncodeMp3 { .. } => "encode_mp3",
            Self::EncodeOpus { .. } => "encode_opus",
            Self::RemuxTrimmed { .. } => "remux_trimmed",
            Self::KeepStream { .. } => "keep_stream",
            Self::StreamView { .. } => "stream_view",
            Self::Fixup { .. } => "fixup",
            Self::PackageM4b { .. } => "package_m4b",
            Self::AlignChapters { .. } => "align_chapters",
            Self::ExtractArchive { .. } => "extract_archive",
        }
    }

    /// Create the output directories this job needs.
    ///
    /// Both Landlock and Seatbelt reject a rule naming a path that does not
    /// exist, so the destination has to be created before the jail is built.
    ///
    /// # Errors
    ///
    /// Propagates directory-creation failures.
    pub fn prepare_output_dirs(&self) -> std::io::Result<()> {
        for dir in self.write_dirs() {
            match std::fs::create_dir_all(&dir) {
                Ok(()) => {}
                // Windows AppContainer guests can see ERROR_ALREADY_EXISTS (183)
                // from CreateDirectory when the host already made the directory.
                // Only succeed when the path is a directory — a colliding file
                // must remain an error.
                Err(_) if dir.is_dir() => {}
                Err(err) => return Err(err),
            }
        }
        Ok(())
    }

    /// Check that every declared input is readable.
    ///
    /// Called before the codecs run so a missing or jailed-away input produces
    /// [`crate::MediaError::InputMissing`] naming the path, rather than a bare
    /// `No such file or directory` from somewhere inside a decoder.
    fn check_inputs(&self) -> Result<()> {
        for path in self.read_paths() {
            if !path.exists() {
                return Err(crate::MediaError::InputMissing(path));
            }
        }
        Ok(())
    }

    /// Execute the job on the calling thread.
    ///
    /// This is the entry point the worker binary calls after confining itself.
    /// It is also used directly when process isolation is turned off.
    ///
    /// # Errors
    ///
    /// Returns [`crate::MediaError::InputMissing`] when a declared input cannot
    /// be reached, and propagates codec and I/O failures otherwise.
    pub fn run(self) -> Result<MediaJobOutput> {
        self.check_inputs()?;
        match self {
            Self::EncodeMp3 {
                input,
                output,
                lame,
                max_sample_rate,
                max_output_bytes,
            } => {
                crate::mp3::encode_to_mp3_native(
                    &input,
                    &output,
                    &lame,
                    max_sample_rate,
                    max_output_bytes,
                )?;
                Ok(MediaJobOutput::File { output })
            }
            Self::EncodeOpus {
                input,
                output,
                options,
                max_output_bytes,
            } => {
                crate::opus_enc::encode_to_opus_native(&input, &output, options, max_output_bytes)?;
                Ok(MediaJobOutput::File { output })
            }
            Self::RemuxTrimmed {
                input,
                output,
                trim,
            } => {
                crate::native::remux_trimmed(&input, &output, trim)?;
                Ok(MediaJobOutput::File { output })
            }
            Self::KeepStream {
                input,
                output,
                track,
            } => {
                crate::native::keep_stream(&input, &output, track)?;
                Ok(MediaJobOutput::File { output })
            }
            Self::StreamView {
                input,
                output,
                track,
            } => {
                let (source_start, source_len) =
                    crate::native::stream_view(&input, &output, track)?;
                Ok(MediaJobOutput::StreamView {
                    output,
                    source_start,
                    source_len,
                })
            }
            Self::Fixup { request } => {
                let output = request.output.clone();
                crate::metadata::fixup_audiobook_sync(&request)?;
                Ok(MediaJobOutput::File { output })
            }
            Self::PackageM4b { request } => {
                let done = crate::package_m4b::package_m4b_from_parts_native(&request)?;
                Ok(MediaJobOutput::FileWithChapters {
                    output: done.output,
                    chapters: done.chapters,
                    track: done.track,
                })
            }
            Self::AlignChapters {
                path,
                chapters,
                options,
            } => Ok(MediaJobOutput::Chapters {
                chapters: crate::chapter_align::align_chapter_starts(&path, &chapters, options),
            }),
            Self::ExtractArchive {
                input,
                output_dir,
                limits,
            } => Ok(MediaJobOutput::Extracted {
                report: Box::new(crate::archive::extract_in_worker(
                    &input,
                    &output_dir,
                    &limits,
                )?),
            }),
        }
    }
}

/// Wire form of a finished job. `Result` is not `Serialize`, so the worker and
/// the pool exchange this instead.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum MediaJobReply {
    /// The job succeeded.
    Ok(MediaJobOutput),
    /// The job failed. Carries the rendered error, since [`crate::MediaError`]
    /// is not reconstructible across a process boundary.
    Err {
        /// Human-readable failure message from the worker.
        message: String,
    },
}

impl From<Result<MediaJobOutput>> for MediaJobReply {
    fn from(result: Result<MediaJobOutput>) -> Self {
        match result {
            Ok(output) => Self::Ok(output),
            Err(err) => Self::Err {
                message: err.to_string(),
            },
        }
    }
}

/// Convenience for tests and for callers that only need the written file.
impl From<MediaJobOutput> for MediaOutcome {
    fn from(value: MediaJobOutput) -> Self {
        Self {
            output: value.output().map(Path::to_path_buf).unwrap_or_default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_job(input: &str, output: &str) -> MediaJob {
        MediaJob::EncodeMp3 {
            input: PathBuf::from(input),
            output: PathBuf::from(output),
            lame: Box::default(),
            max_sample_rate: None,
            max_output_bytes: None,
        }
    }

    #[test]
    fn encode_declares_its_input_and_output_directory() {
        let job = encode_job("/cache/in.m4b", "/out/book/ch1.mp3");
        assert_eq!(job.read_paths(), vec![PathBuf::from("/cache/in.m4b")]);
        assert_eq!(job.write_dirs(), vec![PathBuf::from("/out/book")]);
    }

    /// A stream copy reads its source, writes beside its output, and runs
    /// in process to a file holding only the stream asked for.
    #[test]
    fn keep_stream_copies_the_one_track_it_names() {
        let job = MediaJob::KeepStream {
            input: PathBuf::from("/cache/in.m4b"),
            output: PathBuf::from("/work/es.m4b"),
            track: 2,
        };
        assert_eq!(job.read_paths(), vec![PathBuf::from("/cache/in.m4b")]);
        assert_eq!(job.write_dirs(), vec![PathBuf::from("/work")]);
        assert_eq!(job.label(), "keep_stream");

        let dir = tempfile::tempdir().expect("tempdir");
        let input = dir.path().join("in.m4b");
        let output = dir.path().join("out").join("es.m4b");
        bookclerk_mp4::fixture::ProgressiveFixture::with_generated_samples(4)
            .with_more_audio(vec![vec![7; 6]; 2])
            .write(&input)
            .expect("fixture");
        let job = MediaJob::KeepStream {
            input: input.clone(),
            output: output.clone(),
            track: 2,
        };
        let done = job.run().expect("keep stream");
        assert_eq!(done.output(), Some(output.as_path()));
        let kept = bookclerk_mp4::parse_mp4(&output).expect("parse");
        assert_eq!(kept.audio.track_id, Some(2));
        assert!(kept.more_audio.is_empty());

        let missing = MediaJob::KeepStream {
            input: dir.path().join("absent.m4b"),
            output,
            track: 2,
        };
        assert!(matches!(
            missing.run(),
            Err(crate::MediaError::InputMissing(_))
        ));
    }

    #[test]
    fn stream_view_writes_the_header_and_names_the_range() {
        let job = MediaJob::StreamView {
            input: PathBuf::from("/cache/boxes.bin"),
            output: PathBuf::from("/cache/views/es.head"),
            track: 2,
        };
        assert_eq!(job.read_paths(), vec![PathBuf::from("/cache/boxes.bin")]);
        assert_eq!(job.write_dirs(), vec![PathBuf::from("/cache/views")]);
        assert_eq!(job.label(), "stream_view");

        let dir = tempfile::tempdir().expect("tempdir");
        let stored = dir.path().join("book.m4b");
        bookclerk_mp4::fixture::ProgressiveFixture::with_generated_samples(4)
            .with_more_audio(vec![vec![7; 6]; 2])
            .write(&stored)
            .expect("fixture");
        let file = std::fs::read(&stored).expect("read");
        let size = u64::try_from(file.len()).expect("len");
        // The host hands over `ftyp` then `moov`, found by their headers.
        let mut boxes = Vec::new();
        let mut at = 0u64;
        while at < size {
            let start = usize::try_from(at).expect("offset");
            let top = bookclerk_mp4::TopLevelBox::parse(&file[start..], at, size).expect("box");
            let end = usize::try_from(top.end()).expect("end");
            if &top.kind == b"ftyp" || &top.kind == b"moov" {
                boxes.extend_from_slice(&file[start..end]);
            }
            at = top.end();
        }
        let input = dir.path().join("boxes.bin");
        std::fs::write(&input, &boxes).expect("write boxes");
        let output = dir.path().join("views").join("es.head");
        let done = MediaJob::StreamView {
            input,
            output: output.clone(),
            track: 2,
        }
        .run()
        .expect("view");
        let MediaJobOutput::StreamView {
            source_start,
            source_len,
            ..
        } = done
        else {
            panic!("a view answers with its range");
        };
        assert_eq!(done.output(), Some(output.as_path()));
        let header = std::fs::read(&output).expect("header");
        let start = usize::try_from(source_start).expect("start");
        let len = usize::try_from(source_len).expect("len");
        let view = dir.path().join("view.m4b");
        std::fs::write(
            &view,
            [header.as_slice(), &file[start..start + len]].concat(),
        )
        .expect("write view");
        let kept = bookclerk_mp4::parse_mp4(&view).expect("parse view");
        assert_eq!(kept.audio.track_id, Some(2));
        assert!(kept.more_audio.is_empty());
    }

    #[test]
    fn opus_encode_declares_its_input_and_output_directory() {
        let job = MediaJob::EncodeOpus {
            input: PathBuf::from("/cache/in.m4b"),
            output: PathBuf::from("/out/book/book.opus"),
            options: OpusEncodeOptions {
                bitrate_kbps: 32,
                mono: true,
            },
            max_output_bytes: None,
        };
        assert_eq!(job.read_paths(), vec![PathBuf::from("/cache/in.m4b")]);
        assert_eq!(job.write_dirs(), vec![PathBuf::from("/out/book")]);
        assert_eq!(job.label(), "encode_opus");
    }

    #[test]
    fn package_declares_every_part_as_readable() {
        let job = MediaJob::PackageM4b {
            request: Box::new(PackageM4bRequest {
                parts: vec![PathBuf::from("/cache/a.mp3"), PathBuf::from("/cache/b.mp3")],
                output: PathBuf::from("/out/book.m4b"),
                chapter_titles: vec![],
                keep_codec: false,
            }),
        };
        assert_eq!(job.read_paths().len(), 2);
        assert_eq!(job.write_dirs(), vec![PathBuf::from("/out")]);
    }

    #[test]
    fn align_writes_nothing() {
        let job = MediaJob::AlignChapters {
            path: PathBuf::from("/cache/book.m4b"),
            chapters: vec![("One".into(), 0)],
            options: ChapterAlignOptions::default(),
        };
        assert!(job.write_dirs().is_empty());
    }

    #[test]
    fn cover_art_is_declared_readable() {
        let mut request = fixup_request();
        request.cover = Some(PathBuf::from("/cache/cover.jpg"));
        let job = MediaJob::Fixup {
            request: Box::new(request),
        };
        assert!(job
            .read_paths()
            .contains(&PathBuf::from("/cache/cover.jpg")));
    }

    #[test]
    fn jobs_round_trip_through_json() {
        let job = encode_job("/cache/in.m4b", "/out/ch1.mp3");
        let encoded = serde_json::to_string(&job).expect("serialize");
        let decoded: MediaJob = serde_json::from_str(&encoded).expect("deserialize");
        assert_eq!(decoded.label(), "encode_mp3");
        assert_eq!(decoded.read_paths(), job.read_paths());
    }

    #[test]
    fn replies_round_trip_through_json() {
        let reply = MediaJobReply::Ok(MediaJobOutput::FileWithChapters {
            output: PathBuf::from("/out/book.m4b"),
            chapters: vec![("One".into(), 0), ("Two".into(), 1_000)],
            track: Some(2),
        });
        let encoded = serde_json::to_string(&reply).expect("serialize");
        let decoded: MediaJobReply = serde_json::from_str(&encoded).expect("deserialize");
        match decoded {
            MediaJobReply::Ok(output) => {
                assert_eq!(output.chapters().map(<[_]>::len), Some(2));
                assert_eq!(output.output(), Some(Path::new("/out/book.m4b")));
            }
            MediaJobReply::Err { message } => panic!("expected ok, got {message}"),
        }
    }

    fn fixup_request() -> FixupRequest {
        FixupRequest {
            input: PathBuf::from("/cache/in.m4b"),
            output: PathBuf::from("/out/book.m4b"),
            title: "Title".into(),
            author: None,
            narrator: None,
            cover: None,
            chapters: vec![],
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
        }
    }
}
