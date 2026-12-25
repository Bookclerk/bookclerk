//! Running one [`MediaJob`].

use bookclerk_media::{MediaError, MediaJob, MediaJobOutput, Result};

/// Execute the job on the calling thread.
///
/// This is the entry point the worker binary calls after confining itself.
/// Tests without a worker binary call it through [`crate::in_process_pool`].
///
/// # Errors
///
/// Returns [`MediaError::InputMissing`] when a declared input cannot
/// be reached, and propagates codec and I/O failures otherwise.
pub fn run(job: MediaJob) -> Result<MediaJobOutput> {
    check_inputs(&job)?;
    match job {
        MediaJob::EncodeMp3 {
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
        MediaJob::EncodeOpus {
            input,
            output,
            options,
            max_output_bytes,
        } => {
            crate::opus_enc::encode_to_opus_native(&input, &output, options, max_output_bytes)?;
            Ok(MediaJobOutput::File { output })
        }
        MediaJob::RemuxTrimmed {
            input,
            output,
            trim,
        } => {
            crate::native::remux_trimmed(&input, &output, trim)?;
            Ok(MediaJobOutput::File { output })
        }
        MediaJob::KeepStream {
            input,
            output,
            track,
        } => {
            crate::native::keep_stream(&input, &output, track)?;
            Ok(MediaJobOutput::File { output })
        }
        MediaJob::StreamView {
            input,
            output,
            track,
        } => {
            let (source_start, source_len) = crate::native::stream_view(&input, &output, track)?;
            Ok(MediaJobOutput::StreamView {
                output,
                source_start,
                source_len,
            })
        }
        MediaJob::Fixup { request } => {
            let output = request.output.clone();
            crate::metadata::fixup_audiobook_sync(&request)?;
            Ok(MediaJobOutput::File { output })
        }
        MediaJob::PackageM4b { request } => {
            let done = crate::package_m4b::package_m4b_from_parts_native(&request)?;
            Ok(MediaJobOutput::FileWithChapters {
                output: done.output,
                chapters: done.chapters,
                track: done.track,
            })
        }
        MediaJob::AlignChapters {
            path,
            chapters,
            options,
        } => Ok(MediaJobOutput::Chapters {
            chapters: crate::chapter_align::align_chapter_starts(&path, &chapters, options),
        }),
        MediaJob::ExtractArchive {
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

/// Check that every declared input is readable.
///
/// Called before the codecs run so a missing or jailed-away input produces
/// [`MediaError::InputMissing`] naming the path, rather than a bare
/// `No such file or directory` from somewhere inside a decoder.
fn check_inputs(job: &MediaJob) -> Result<()> {
    for path in job.read_paths() {
        if !path.exists() {
            return Err(MediaError::InputMissing(path));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stream copy writes a file holding only the stream asked for.
    #[test]
    fn keep_stream_copies_the_one_track_it_names() {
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
        let done = run(job).expect("keep stream");
        assert_eq!(done.output(), Some(output.as_path()));
        let kept = bookclerk_mp4::parse_mp4(&output).expect("parse");
        assert_eq!(kept.audio.track_id, Some(2));
        assert!(kept.more_audio.is_empty());

        let missing = MediaJob::KeepStream {
            input: dir.path().join("absent.m4b"),
            output,
            track: 2,
        };
        assert!(matches!(run(missing), Err(MediaError::InputMissing(_))));
    }

    #[test]
    fn stream_view_writes_the_header_and_names_the_range() {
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
        let done = run(MediaJob::StreamView {
            input,
            output: output.clone(),
            track: 2,
        })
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
}
