//! The single-stream view of one audio track of a stored MP4, built for a
//! player that plays one language of a file holding several
//! (`docs/adr/audio-streams.md`).
//!
//! The host walks the stored file's top-level box headers with ranged
//! reads ([`header_boxes`]), copies its `ftyp` and `moov` into a scratch
//! file, and hands that to the confined media worker
//! ([`MediaJob::StreamView`]), which rebuilds the `moov` around the one
//! track and writes the view's header. The host never parses the sample
//! tables itself; it checks only that the worker's answer stays inside
//! the stored file and the size the input allows ([`MediaPool::stream_view`]).

use std::path::Path;

use bookclerk_mp4::{TopLevelBox, MAX_TOP_LEVEL_BOXES, TOP_LEVEL_HEADER_BYTES};
use bookclerk_tags::ByteSpan;

use crate::error::{MediaError, Result};
use crate::job::{MediaJob, MediaJobOutput};
use crate::native::MAX_STREAM_VIEW_INPUT_BYTES;
use crate::pool::MediaPool;
use crate::tag_worker::RangeSource;

/// Where a view's media lies in the stored file: the bytes a player reads
/// after the view's header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewRange {
    /// Where the view's media begins in the stored file.
    pub source_start: u64,
    /// How many bytes of the stored file follow the header.
    pub source_len: u64,
}

/// The bytes of an MP4's `mdat` header: the most a view's header may add
/// to the boxes it was built from.
const MDAT_HEADER_BYTES: u64 = 16;

/// Reads a stored MP4's `ftyp` box followed by its `moov` box, found by
/// walking the top-level box headers with ranged reads. Only the headers
/// and those two boxes are read, never the audio.
///
/// # Arguments
///
/// * `size` - The stored file's size in bytes.
/// * `source` - Where its bytes come from.
///
/// # Returns
///
/// The `ftyp` box's bytes then the `moov` box's, as one buffer.
///
/// # Errors
///
/// [`MediaError::Io`] when `source` fails, and an MP4 error when the
/// file's first box is not `ftyp`, a box header is malformed, the file
/// has more than [`MAX_TOP_LEVEL_BOXES`] top-level boxes before its
/// `moov`, holds no `moov`, or the two boxes are over the 64 MiB the
/// worker reads for a stream view.
pub async fn header_boxes<S: RangeSource>(size: u64, source: &S) -> Result<Vec<u8>> {
    let mut ftyp: Option<Vec<u8>> = None;
    let mut at = 0u64;
    for _ in 0..MAX_TOP_LEVEL_BOXES {
        if at >= size {
            break;
        }
        let want = u64::try_from(TOP_LEVEL_HEADER_BYTES)
            .unwrap_or(16)
            .min(size - at);
        let head = source
            .read_range(ByteSpan {
                offset: at,
                len: want,
            })
            .await?;
        let found = TopLevelBox::parse(&head, at, size)?;
        let whole = |found: TopLevelBox| async move {
            source
                .read_range(ByteSpan {
                    offset: found.offset,
                    len: found.len,
                })
                .await
                .map_err(MediaError::from)
        };
        match &found.kind {
            b"ftyp" if ftyp.is_none() && at == 0 => {
                if found.len > MAX_STREAM_VIEW_INPUT_BYTES {
                    return Err(too_large());
                }
                ftyp = Some(whole(found).await?);
            }
            b"moov" => {
                let Some(mut boxes) = ftyp else {
                    return Err(no_ftyp());
                };
                let total = u64::try_from(boxes.len())
                    .unwrap_or(u64::MAX)
                    .saturating_add(found.len);
                if total > MAX_STREAM_VIEW_INPUT_BYTES {
                    return Err(too_large());
                }
                boxes.extend_from_slice(&whole(found).await?);
                return Ok(boxes);
            }
            _ if at == 0 => return Err(no_ftyp()),
            _ => {}
        }
        at = found.end();
    }
    Err(
        bookclerk_mp4::Mp4Error::container("no moov box among the file's first top-level boxes")
            .into(),
    )
}

/// The error for boxes over [`MAX_STREAM_VIEW_INPUT_BYTES`].
fn too_large() -> MediaError {
    bookclerk_mp4::Mp4Error::container("the ftyp and moov boxes are too large for a stream view")
        .into()
}

/// The error for a file that does not start with `ftyp`.
fn no_ftyp() -> MediaError {
    bookclerk_mp4::Mp4Error::container("the file does not start with an ftyp box").into()
}

impl MediaPool {
    /// Builds the single-stream view of the audio track whose `tkhd` id is
    /// `track`, in a stored MP4 read through `source`, and writes its header
    /// to `output`.
    ///
    /// The `ftyp` and `moov` boxes are read here ([`header_boxes`]) into
    /// `scratch`, which is removed afterwards; the confined worker builds
    /// the header from them and takes a job slot. Its answer is checked:
    /// the range it names must lie inside the stored file, and the header
    /// can be at most an `mdat` header longer than the boxes it came from.
    ///
    /// # Arguments
    ///
    /// * `size` - The stored file's size in bytes.
    /// * `source` - Where its bytes come from.
    /// * `track` - The audio track's `tkhd` id (the stream's `track_ref`).
    /// * `scratch` - A path for the boxes the worker reads; its directory
    ///   must exist.
    /// * `output` - Where the worker writes the header.
    ///
    /// # Returns
    ///
    /// Where the view's media lies in the stored file.
    ///
    /// # Errors
    ///
    /// What [`header_boxes`] returns, [`MediaError::Io`] when the scratch
    /// file cannot be written, what the job returns
    /// ([`MediaPool::run`]), and [`MediaError::Worker`] for an answer that
    /// breaks the checks above.
    pub async fn stream_view<S: RangeSource>(
        &self,
        size: u64,
        source: &S,
        track: u32,
        scratch: &Path,
        output: &Path,
    ) -> Result<ViewRange> {
        let boxes = header_boxes(size, source).await?;
        let input_len = u64::try_from(boxes.len()).unwrap_or(u64::MAX);
        tokio::fs::write(scratch, &boxes).await?;
        drop(boxes);
        let done = self
            .run(MediaJob::StreamView {
                input: scratch.to_path_buf(),
                output: output.to_path_buf(),
                track,
            })
            .await;
        // Best effort: a scratch file left behind is only disk.
        let _ = tokio::fs::remove_file(scratch).await;
        let refused = |detail: &str| MediaError::Worker {
            job: "stream_view",
            detail: detail.to_owned(),
        };
        let MediaJobOutput::StreamView {
            source_start,
            source_len,
            ..
        } = done?
        else {
            return Err(refused("the worker answered another job's output"));
        };
        let header_len = tokio::fs::metadata(output).await?.len();
        let inside = source_start
            .checked_add(source_len)
            .is_some_and(|end| end <= size);
        if !inside || header_len == 0 || header_len > input_len.saturating_add(MDAT_HEADER_BYTES) {
            let _ = tokio::fs::remove_file(output).await;
            return Err(refused("the view lies outside the stored file"));
        }
        Ok(ViewRange {
            source_start,
            source_len,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::FileRange;

    /// A progressive two-track fixture on disk, with its bytes.
    fn two_tracks(dir: &Path) -> (std::path::PathBuf, Vec<u8>) {
        let stored = dir.join("book.m4b");
        bookclerk_mp4::fixture::ProgressiveFixture::with_generated_samples(4)
            .with_more_audio(vec![vec![7; 6]; 2])
            .write(&stored)
            .expect("fixture");
        let bytes = std::fs::read(&stored).expect("read");
        (stored, bytes)
    }

    #[tokio::test]
    async fn the_walk_reads_ftyp_then_moov_and_nothing_else() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (stored, bytes) = two_tracks(dir.path());
        let size = u64::try_from(bytes.len()).expect("len");
        let boxes = header_boxes(size, &FileRange::new(&stored))
            .await
            .expect("boxes");
        assert_eq!(&boxes[4..8], b"ftyp");
        let ftyp = TopLevelBox::parse(&boxes, 0, size).expect("ftyp");
        let after = usize::try_from(ftyp.len).expect("len");
        assert_eq!(&boxes[after + 4..after + 8], b"moov");
        assert!(boxes.len() < bytes.len(), "the audio is never read");
    }

    #[tokio::test]
    async fn a_file_that_is_not_an_mp4_is_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("x.mp3");
        let mut bytes = vec![0, 0, 0, 16];
        bytes.extend_from_slice(b"free");
        bytes.extend_from_slice(&[0; 8]);
        std::fs::write(&path, &bytes).expect("write");
        let err = header_boxes(16, &FileRange::new(&path))
            .await
            .expect_err("no ftyp");
        assert!(err.to_string().contains("ftyp"), "{err}");
    }

    #[tokio::test]
    async fn a_file_with_no_moov_is_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("x.m4b");
        let mut bytes = vec![0, 0, 0, 16];
        bytes.extend_from_slice(b"ftypM4B ");
        bytes.extend_from_slice(&[0; 4]);
        bytes.extend_from_slice(&[0, 0, 0, 8]);
        bytes.extend_from_slice(b"mdat");
        std::fs::write(&path, &bytes).expect("write");
        let err = header_boxes(24, &FileRange::new(&path))
            .await
            .expect_err("no moov");
        assert!(err.to_string().contains("moov"), "{err}");
    }

    #[tokio::test]
    async fn the_pool_builds_a_checked_view() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (stored, bytes) = two_tracks(dir.path());
        let size = u64::try_from(bytes.len()).expect("len");
        let pool = MediaPool::new(crate::MediaPoolConfig {
            confinement: crate::Confinement::Off,
            ..crate::MediaPoolConfig::default()
        });
        let output = dir.path().join("view.head");
        let range = pool
            .stream_view(
                size,
                &FileRange::new(&stored),
                2,
                &dir.path().join("boxes.bin"),
                &output,
            )
            .await
            .expect("view");
        assert!(
            !dir.path().join("boxes.bin").exists(),
            "the scratch is removed"
        );
        let header = std::fs::read(&output).expect("header");
        let start = usize::try_from(range.source_start).expect("start");
        let len = usize::try_from(range.source_len).expect("len");
        let view = dir.path().join("view.m4b");
        std::fs::write(
            &view,
            [header.as_slice(), &bytes[start..start + len]].concat(),
        )
        .expect("view");
        let kept = bookclerk_mp4::parse_mp4(&view).expect("parse");
        assert_eq!(kept.audio.track_id, Some(2));
    }
}
