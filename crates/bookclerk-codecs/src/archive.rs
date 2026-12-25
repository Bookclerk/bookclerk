//! Expanding uploaded archives, after the worker has confined itself.

use std::path::Path;

use bookclerk_archive::{DirSink, ExtractReport, Limits};
use bookclerk_media::{MediaError, Result};

/// Runs the walk inside the worker, after it has confined itself.
///
/// # Errors
///
/// [`MediaError::Archive`] when the input is not an archive this worker
/// expands, and [`MediaError::Io`] when it cannot be read.
pub(crate) fn extract_in_worker(
    input: &Path,
    output_dir: &Path,
    limits: &Limits,
) -> Result<ExtractReport> {
    let file = std::fs::File::open(input)?;
    let mut sink = DirSink::new(output_dir);
    bookclerk_archive::extract(std::io::BufReader::new(file), limits, &mut sink).map_err(|err| {
        match err {
            bookclerk_archive::ExtractError::Io(io) => MediaError::Io(io),
            bookclerk_archive::ExtractError::NotArchive => MediaError::Archive(err.to_string()),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_archive::fixtures::{zip_of, ZipEntry};
    use bookclerk_media::check_archive_report;

    #[test]
    fn the_in_worker_walk_writes_and_the_check_accepts_it() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("book.zip");
        std::fs::write(
            &input,
            zip_of(&[
                ZipEntry::Stored("Book/01.mp3", b"audio"),
                ZipEntry::Symlink("Book/link", "/etc/passwd"),
            ]),
        )
        .unwrap();
        let out = dir.path().join("out");
        std::fs::create_dir(&out).unwrap();
        let limits = Limits::UPLOAD_DEFAULTS;
        let report = extract_in_worker(&input, &out, &limits).unwrap();
        assert_eq!(report.written.len(), 1);
        assert_eq!(report.refused.len(), 1);
        check_archive_report(&report, &out, &limits).unwrap();
    }
}
