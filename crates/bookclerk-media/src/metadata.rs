//! The metadata fix-up a host asks the media worker for.

use std::path::PathBuf;

use crate::error::{MediaError, Result};
use crate::MediaOutcome;

/// Product / CLI name written into tool attribution tags.
pub const BOOKCLERK_TOOL_NAME: &str = "bookclerk";

/// Request to fix up audiobook metadata after decrypt / download.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FixupRequest {
    /// Absolute path of the clear media file to tag (copied/written to output).
    pub input: PathBuf,
    /// Absolute path where the tagged file should be written.
    pub output: PathBuf,
    /// Primary title embedded in the container tags.
    pub title: String,
    /// Author / artist tag when known.
    pub author: Option<String>,
    /// Narrator tag when known (ABS / iTunes freeform).
    pub narrator: Option<String>,
    /// Optional cover image path to embed (JPEG/PNG).
    pub cover: Option<PathBuf>,
    /// Chapter titles + start offsets in milliseconds, embedded as a
    /// QuickTime chapter track in an M4B and as ID3 `CHAP`/`CTOC` frames in
    /// an MP3.
    pub chapters: Vec<(String, u64)>,
    /// When true, replace any chapters the file already has (an M4B chapter
    /// list/track, or MP3 `CHAP`/`CTOC` frames) with [`Self::chapters`]
    /// (used when overlaying Audible chapter trees onto Libro packaged M4Bs).
    /// In an M4B of several audio streams the list is the main stream's (the
    /// enabled one, else the first); another stream's own chapter track is
    /// kept either way.
    /// When false, preserve existing chapters if the file already has them.
    pub replace_chapters: bool,
    /// Subtitle / album subtitle when known.
    pub subtitle: Option<String>,
    /// Publisher imprint for the publisher tag.
    pub publisher: Option<String>,
    /// Publish year as a string (e.g. `"2011"`).
    pub year: Option<String>,
    /// Genre string; multiple genres should use `;` separators for ABS.
    pub genre: Option<String>,
    /// Series name written to Tone / ABS freeform atoms when set.
    pub series: Option<String>,
    /// Series sequence string (e.g. `"1"`) for ABS freeform atoms.
    pub series_index: Option<String>,
    /// Amazon ASIN written to freeform metadata when set.
    pub asin: Option<String>,
    /// ISBN written to freeform metadata when set.
    pub isbn: Option<String>,
    /// Long description / comment body when set.
    pub description: Option<String>,
    /// Content language tag when set.
    pub language: Option<String>,
    /// Tool attribution (`bookclerk 0.1.0`). Defaults to [`bookclerk_tool_tag`] when `None`.
    pub tool: Option<String>,
    /// True to leave the file's album tag as it is rather than set it from
    /// `title`: a write of only the title and language (metadata fix-up
    /// off) changes nothing else.
    #[serde(default)]
    pub keep_album: bool,
}

/// `bookclerk <version>` string embedded in encoder / freeform TOOL tags.
#[must_use]
pub fn bookclerk_tool_tag() -> String {
    format!("{BOOKCLERK_TOOL_NAME} {}", env!("CARGO_PKG_VERSION"))
}

/// Apply metadata tags, optional cover embed, and optional chapters.
///
/// Runs in a confined media worker; see the [crate] documentation.
///
/// # Errors
///
/// Returns [`MediaError::InputMissing`] when the input does not exist,
/// [`MediaError::OutputMissing`] when the worker reported success but wrote
/// nothing, and propagates tag-writing and worker failures otherwise.
pub async fn fixup_audiobook(req: FixupRequest) -> Result<MediaOutcome> {
    if !req.input.exists() {
        return Err(MediaError::InputMissing(req.input));
    }
    let output = req.output.clone();
    let pool = crate::pool();
    pool.run(crate::MediaJob::Fixup {
        request: Box::new(req),
    })
    .await?;

    if !output.exists() {
        return Err(MediaError::OutputMissing(output));
    }
    Ok(MediaOutcome { output })
}
