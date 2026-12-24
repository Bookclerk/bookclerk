//! The languages one stored copy of an edition plays, and which stream of
//! each file plays each (`docs/adr/audio-streams.md`, decision 5).
//!
//! A copy whose files hold a stream per language (an MP4 kept with every
//! audio track) plays one language at a time: a session records the
//! language it plays, each of its tracks is served as the single-stream
//! view of that language's stream ([`crate::stream_views`]), and the
//! listener's position is measured on that language's timeline. A copy
//! with one stream per file plays as it always did, in no language in
//! particular, and so does a copy with a file of several streams in a
//! container that has no single-stream view yet (Matroska, WebM): it plays
//! that file's default stream.

use bookclerk_library::{
    AudioStream, ChapterLanguage, EditionChapters, LibraryError, LibraryStore, PlaybackEdition,
    PlaybackMs, ProbedAudioFile,
};

/// What one copy's files hold, in play order.
#[derive(Debug, Clone, Default)]
pub struct CopyLanguages {
    /// Each track's probed file, in play order; `None` for a file the
    /// library has no row of.
    files: Vec<Option<ProbedAudioFile>>,
    /// The languages the copy reads in, the first file's default stream's
    /// first; empty unless some file holds more than one stream and the
    /// streams read in at least two languages.
    languages: Vec<String>,
}

impl CopyLanguages {
    /// What the files at `keys` on `destination` hold, from their last
    /// probes.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn read(
        library: &LibraryStore,
        edition_id: &str,
        destination: &str,
        keys: &[String],
    ) -> Result<Self, LibraryError> {
        let files = library.edition_audio_files(edition_id).await?;
        Ok(Self::of(&files, destination, keys))
    }

    /// [`Self::read`] over files already read.
    #[must_use]
    pub fn of(files: &[ProbedAudioFile], destination: &str, keys: &[String]) -> Self {
        let files: Vec<Option<ProbedAudioFile>> = keys
            .iter()
            .map(|key| {
                files
                    .iter()
                    .find(|file| file.destination == destination && &file.storage_key == key)
                    .cloned()
            })
            .collect();
        // Only an MP4 has a single-stream view to serve, so a copy with a
        // file of several streams in another container (Matroska, WebM)
        // plays its default stream and offers no choice.
        let several = files.iter().flatten().any(|file| file.streams.len() > 1)
            && files
                .iter()
                .flatten()
                .filter(|file| file.streams.len() > 1)
                .all(|file| {
                    file.probe
                        .as_ref()
                        .is_some_and(|probe| probe.content_type == "audio/mp4")
                });
        let mut languages: Vec<String> = Vec::new();
        if several {
            for file in files.iter().flatten() {
                let default = file.default_stream();
                let readings = default.into_iter().chain(file.streams.iter());
                for stream in readings.filter(|stream| stream.role.is_reading()) {
                    if let Some(language) = &stream.language {
                        if !languages.contains(language) {
                            languages.push(language.clone());
                        }
                    }
                }
            }
        }
        if languages.len() < 2 {
            languages.clear();
        }
        Self { files, languages }
    }

    /// The languages a listener can pick between; empty when there is no
    /// choice to make.
    #[must_use]
    pub fn languages(&self) -> &[String] {
        &self.languages
    }

    /// The language a session plays, the first of these the copy holds:
    /// the listener's pick, the language their position was measured in,
    /// the player's preferred languages in order, the edition's own, then
    /// the first file's default stream's. `None` when the copy offers no
    /// choice.
    ///
    /// # Arguments
    ///
    /// * `picked` - The listener's pick (a normalized code).
    /// * `progress` - The language of their stored position.
    /// * `preferred` - The player's languages, as it sent them; each is
    ///   normalized, and one this library does not recognize is skipped.
    /// * `edition` - The edition's own language.
    #[must_use]
    pub fn choose(
        &self,
        picked: Option<&str>,
        progress: Option<&str>,
        preferred: &[String],
        edition: Option<&str>,
    ) -> Option<String> {
        let first = self.languages.first()?;
        let preferred = preferred
            .iter()
            .filter_map(|tag| bookclerk_resolve::language::normalize_language(tag));
        [picked.map(str::to_owned), progress.map(str::to_owned)]
            .into_iter()
            .flatten()
            .chain(preferred)
            .chain(edition.map(str::to_owned))
            .find(|language| self.languages.contains(language))
            .or_else(|| Some(first.clone()))
    }

    /// The language of the first file's default stream: the one a player
    /// that picks none hears, and so the one a position recorded with no
    /// language was measured in.
    #[must_use]
    pub fn default_language(&self) -> Option<&str> {
        self.files
            .iter()
            .flatten()
            .next()
            .and_then(ProbedAudioFile::default_stream)
            .and_then(|stream| stream.language.as_deref())
    }

    /// The stream track `index` plays in `language`, when its file holds
    /// more than one: a file with one stream is served whole.
    #[must_use]
    pub fn stream_for(&self, index: usize, language: Option<&str>) -> Option<&AudioStream> {
        let file = self.files.get(index)?.as_ref()?;
        if file.streams.len() < 2 {
            return None;
        }
        file.stream_in(language)
    }

    /// [`Self::stream_for`] when the file has a single-stream view to read
    /// it through: only an MP4 does.
    #[must_use]
    pub fn view_for(&self, index: usize, language: Option<&str>) -> Option<&AudioStream> {
        let probe = self.files.get(index)?.as_ref()?.probe.as_ref()?;
        (probe.content_type == "audio/mp4")
            .then(|| self.stream_for(index, language))
            .flatten()
    }

    /// The copy's running time in `language`: each file's stream in that
    /// language (its only stream, or its default when it has none in it),
    /// summed; `None` when a file states none.
    #[must_use]
    pub fn duration_ms(&self, language: Option<&str>) -> Option<u64> {
        self.files.iter().try_fold(0u64, |sum, file| {
            let file = file.as_ref()?;
            let stream = file.stream_in(language)?;
            Some(sum.saturating_add(stream.duration_ms?))
        })
    }

    /// The chapter timeline `language` plays on: the edition's own when it
    /// is the edition's language, or, when the edition's is unknown, the
    /// language of the first file's default stream (which the edition's
    /// chapters were measured on). With no language, a copy that holds a
    /// file of several streams but offers no choice (a Matroska or WebM
    /// file, served whole) plays its default stream, so it plays that
    /// stream's language's chapters.
    #[must_use]
    pub fn chapter_language(
        &self,
        language: Option<&str>,
        edition: &PlaybackEdition,
    ) -> ChapterLanguage {
        let whole_default = || {
            let several = self
                .files
                .iter()
                .flatten()
                .any(|file| file.streams.len() > 1);
            (self.languages.is_empty() && several)
                .then(|| self.default_language())
                .flatten()
        };
        let Some(language) = language.or_else(whole_default) else {
            return ChapterLanguage::Edition;
        };
        let own = edition
            .language
            .as_deref()
            .or_else(|| self.default_language());
        if own.is_none_or(|own| own == language) {
            ChapterLanguage::Edition
        } else {
            ChapterLanguage::Other(language.to_owned())
        }
    }
}

/// The chapters a copy plays in `language` ([`CopyLanguages::chapter_language`]):
/// with a copy, [`LibraryStore::chapters_for_copy_in`] on that timeline,
/// which prefers the copy's own list when its running time in `playing`
/// is off the resolved list's; without one, the list the edition
/// resolved in that language, or none.
///
/// # Arguments
///
/// * `library` - The library.
/// * `edition_id` - The edition.
/// * `copy` - The copy's destination and audio keys, when one plays.
/// * `language` - The chapter timeline.
/// * `playing` - The language the copy plays in; `None` for its default
///   stream.
///
/// # Errors
///
/// Returns the read error.
pub async fn chapters_in(
    library: &LibraryStore,
    edition_id: &str,
    copy: Option<(&str, &[String])>,
    language: &ChapterLanguage,
    playing: Option<&str>,
) -> Result<Option<EditionChapters>, LibraryError> {
    match copy {
        Some((destination, keys)) => {
            library
                .chapters_for_copy_in(edition_id, destination, keys, language, playing)
                .await
        }
        None => library.edition_chapters_in(edition_id, language).await,
    }
}

/// Where a position measured on one language's chapters falls on
/// another's: the same chapter (by its place in the list), the same
/// fraction of the way through it. Both lists are spans in pre-order
/// ([`bookclerk_library::ChapterSpan`]).
///
/// # Returns
///
/// `None` when either list is empty or the lists differ in length, so the
/// chapters cannot be matched one to one.
#[must_use]
pub fn map_by_chapter(
    position: PlaybackMs,
    from: &[bookclerk_library::ChapterSpan],
    to: &[bookclerk_library::ChapterSpan],
) -> Option<PlaybackMs> {
    if from.is_empty() || from.len() != to.len() {
        return None;
    }
    let at = position.get();
    // The deepest span holding the position: the last that starts at or
    // before it, since spans are in pre-order.
    let index = from
        .iter()
        .rposition(|span| span.start_ms <= at && at < span.end_ms.max(span.start_ms + 1))
        .or_else(|| from.iter().rposition(|span| span.start_ms <= at))?;
    let (source, target) = (&from[index], &to[index]);
    let length = source.end_ms.saturating_sub(source.start_ms);
    let into = at.saturating_sub(source.start_ms).min(length);
    let target_length = target.end_ms.saturating_sub(target.start_ms);
    let offset = if length == 0 {
        0
    } else {
        u64::try_from(u128::from(into) * u128::from(target_length) / u128::from(length))
            .unwrap_or(target_length)
    };
    PlaybackMs::new(target.start_ms.saturating_add(offset))
}

#[cfg(test)]
#[path = "playback_languages_tests.rs"]
mod tests;
