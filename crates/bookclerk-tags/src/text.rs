//! Collecting entries and chapters under the record limits.

use sha2::{Digest, Sha256};

use crate::cache::{Source, Step};
use crate::{
    is_language_tag, AudioCodec, AudioFormat, AudioStream, ByteSpan, Chapter, ChapterSource,
    Container, Duration, EmbeddedCover, PictureFormat, RegionDigest, Sha256Digest, StreamRole,
    TagEntry, TagField, TagRecord, MAX_CHAPTERS, MAX_CHAPTER_TITLE_BYTES, MAX_ENTRIES,
    MAX_KEY_BYTES, MAX_STREAMS, MAX_STREAM_BITRATE_KBPS, MAX_STREAM_NAME_BYTES, MAX_VALUE_BYTES,
    REGION_HASH_VERSION,
};

/// `format` with each value a record may not carry dropped: channels or a
/// rate of zero or over the limits, and an AAC profile on audio that is not
/// AAC. A header that states nonsense states nothing.
fn sane_format(format: AudioFormat, codec: Option<AudioCodec>) -> AudioFormat {
    AudioFormat {
        channels: format
            .channels
            .filter(|channels| (1..=crate::MAX_CHANNELS).contains(channels)),
        sample_rate_hz: format
            .sample_rate_hz
            .filter(|rate| (1..=crate::MAX_SAMPLE_RATE_HZ).contains(rate)),
        aac_profile: format
            .aac_profile
            .filter(|_| codec == Some(AudioCodec::Aac)),
    }
}

/// `stream` with each value a record may not carry dropped: an
/// out-of-range format, a malformed language tag, an empty or
/// over-long name (cut at a character boundary), a zero or absurd bitrate,
/// alternate group 0 (which means none) and a duration over the limit.
fn sane_stream(stream: AudioStream) -> AudioStream {
    let name = stream
        .name
        .as_deref()
        .map(|name| {
            cut(
                name.split('\0').next().unwrap_or_default(),
                MAX_STREAM_NAME_BYTES,
            )
        })
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    AudioStream {
        format: sane_format(stream.format, stream.codec),
        language: stream.language.filter(|tag| usable_language(tag)),
        name,
        bitrate_kbps: stream
            .bitrate_kbps
            .filter(|kbps| (1..=MAX_STREAM_BITRATE_KBPS).contains(kbps)),
        alt_group: stream.alt_group.filter(|&group| group != 0),
        duration: stream
            .duration
            .filter(|duration| duration.ms <= crate::MAX_DURATION_MS),
        ..stream
    }
}

/// Whether `tag` is a language tag a stream keeps: well formed, and not
/// `und` (undetermined) or `zxx` (no linguistic content).
pub(crate) fn usable_language(tag: &str) -> bool {
    is_language_tag(tag) && !tag.eq_ignore_ascii_case("und") && !tag.eq_ignore_ascii_case("zxx")
}

/// `text` cut to at most `max` bytes at a character boundary.
pub(crate) fn cut(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Text from bytes that should be UTF-8, with bad sequences replaced.
pub(crate) fn utf8(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Text from UTF-16 big-endian code units, with bad pairs replaced.
pub(crate) fn utf16be(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
        .collect();
    String::from_utf16_lossy(&units)
}

/// Text from ISO-8859-1 bytes.
pub(crate) fn latin1(bytes: &[u8]) -> String {
    bytes.iter().copied().map(char::from).collect()
}

/// Builds a [`TagRecord`] while enforcing the limits.
#[derive(Debug)]
pub(crate) struct RecordBuilder {
    /// The container being read.
    container: Container,
    /// Entries so far.
    entries: Vec<TagEntry>,
    /// Chapters so far, in file order until [`Self::finish`] sorts them.
    chapters: Vec<Chapter>,
    /// Where the chapters came from.
    chapter_source: Option<ChapterSource>,
    /// The running time.
    pub(crate) duration: Option<Duration>,
    /// The audio encoding of a container with one stream (MP3, FLAC),
    /// once the parser knows it; unused once [`Self::stream`] added any.
    pub(crate) codec: Option<AudioCodec>,
    /// Channels, sample rate and AAC profile of that one stream, as the
    /// parser finds them.
    pub(crate) format: AudioFormat,
    /// Streams a parser of a container with several added, in container
    /// order.
    streams: Vec<AudioStream>,
    /// The cover, once one is found.
    cover: Option<EmbeddedCover>,
    /// The metadata region, as spans in the order they were added.
    region: Vec<ByteSpan>,
    /// Whether something was cut to fit.
    truncated: bool,
}

impl RecordBuilder {
    /// An empty record for `container`.
    pub(crate) fn new(container: Container) -> Self {
        Self {
            container,
            entries: Vec::new(),
            chapters: Vec::new(),
            chapter_source: None,
            duration: None,
            codec: match container {
                Container::Mp3 => Some(AudioCodec::Mp3),
                Container::Flac => Some(AudioCodec::Flac),
                // Set by the parser from the stream's first header.
                Container::Mp4 | Container::Ogg | Container::Matroska | Container::Webm => None,
            },
            format: AudioFormat::default(),
            streams: Vec::new(),
            cover: None,
            region: Vec::new(),
            truncated: false,
        }
    }

    /// Adds one audio stream, in container order. Values the record may
    /// not carry are dropped (see [`sane_stream`]); a stream past
    /// [`MAX_STREAMS`] is dropped and the record marked truncated.
    pub(crate) fn stream(&mut self, stream: AudioStream) {
        if self.streams.len() >= MAX_STREAMS {
            self.truncated = true;
            return;
        }
        if self
            .streams
            .iter()
            .any(|known| known.track_ref == stream.track_ref)
        {
            // A second stream claiming one id is a broken file; the first
            // stands.
            return;
        }
        let cut_name = stream.name.as_deref().is_some_and(|name| {
            name.split('\0').next().unwrap_or_default().len() > MAX_STREAM_NAME_BYTES
        });
        if cut_name {
            self.truncated = true;
        }
        self.streams.push(sane_stream(stream));
    }

    /// The first value of `field` added so far, if any.
    pub(crate) fn first_value(&self, field: &TagField) -> Option<&str> {
        self.entries
            .iter()
            .find(|entry| entry.field == *field)
            .map(|entry| entry.value.as_str())
    }

    /// Adds one value of `field`.
    ///
    /// NUL characters end the value (C-style strings) and surrounding
    /// whitespace is kept. An empty value is skipped; a key over
    /// [`MAX_KEY_BYTES`] drops the entry; a long value is cut.
    pub(crate) fn entry(&mut self, field: TagField, value: &str) {
        let value = value.split('\0').next().unwrap_or_default();
        if value.is_empty() {
            return;
        }
        let key_ok = match &field {
            TagField::Freeform { namespace, name } => {
                !name.is_empty()
                    && name.len() <= MAX_KEY_BYTES
                    && !name.contains('\0')
                    && namespace.as_ref().is_none_or(|ns| {
                        !ns.is_empty() && ns.len() <= MAX_KEY_BYTES && !ns.contains('\0')
                    })
            }
            TagField::Native { id } => {
                !id.is_empty() && id.len() <= MAX_KEY_BYTES && !id.contains('\0')
            }
            TagField::Title
            | TagField::Subtitle
            | TagField::Album
            | TagField::Artist
            | TagField::AlbumArtist
            | TagField::Composer
            | TagField::Genre
            | TagField::Date
            | TagField::Comment
            | TagField::Description
            | TagField::LongDescription
            | TagField::Publisher
            | TagField::Copyright
            | TagField::Language
            | TagField::Track
            | TagField::Disc
            | TagField::Grouping => true,
        };
        if !key_ok || self.entries.len() >= MAX_ENTRIES {
            self.truncated = true;
            return;
        }
        let kept = cut(value, MAX_VALUE_BYTES);
        if kept.len() < value.len() {
            self.truncated = true;
        }
        self.entries.push(TagEntry {
            field,
            value: kept.to_string(),
        });
    }

    /// Adds every NUL-separated value in `value` (ID3v2.4 multi-value text).
    pub(crate) fn entries(&mut self, field: &TagField, value: &str) {
        for part in value.split('\0') {
            self.entry(field.clone(), part);
        }
    }

    /// Adds one file-wide chapter; past [`MAX_CHAPTERS`] in all (with
    /// the streams' own) it is dropped.
    pub(crate) fn chapter(&mut self, start_ms: u64, title: &str) {
        if let Some(chapter) = self.next_chapter(start_ms, title) {
            self.chapters.push(chapter);
        }
    }

    /// Whether the record holds the stream `track_ref`: one past
    /// [`MAX_STREAMS`], or a second claiming a known id, was dropped, and
    /// its chapters need not be read.
    pub(crate) fn holds_stream(&self, track_ref: u64) -> bool {
        self.streams
            .iter()
            .any(|stream| stream.track_ref == track_ref)
    }

    /// Adds one chapter of the stream `track_ref` added earlier, to its own
    /// list ([`AudioStream::chapters`]); past [`MAX_CHAPTERS`] in all it is
    /// dropped, and so is a chapter for a stream the record does not hold.
    pub(crate) fn stream_chapter(&mut self, track_ref: u64, start_ms: u64, title: &str) {
        let Some(at) = self
            .streams
            .iter()
            .position(|stream| stream.track_ref == track_ref)
        else {
            return;
        };
        if let Some(chapter) = self.next_chapter(start_ms, title) {
            self.streams[at].chapters.push(chapter);
        }
    }

    /// Marks the stream `track_ref` added earlier as playing the file-wide
    /// chapters ([`AudioStream::plays_file_chapters`]); the list is not
    /// copied, so it counts once toward [`MAX_CHAPTERS`]. Nothing happens
    /// for a stream the record does not hold.
    pub(crate) fn stream_plays_file_chapters(&mut self, track_ref: u64) {
        if let Some(stream) = self
            .streams
            .iter_mut()
            .find(|stream| stream.track_ref == track_ref)
        {
            stream.plays_file_chapters = true;
        }
    }

    /// The chapter to add, cut to the limits, or `None` (and the record
    /// marked truncated) once [`MAX_CHAPTERS`] chapters are held in all.
    fn next_chapter(&mut self, start_ms: u64, title: &str) -> Option<Chapter> {
        let held = self
            .streams
            .iter()
            .map(|stream| stream.chapters.len())
            .fold(self.chapters.len(), usize::saturating_add);
        if held >= MAX_CHAPTERS {
            self.truncated = true;
            return None;
        }
        let title = title.split('\0').next().unwrap_or_default();
        let kept = cut(title, MAX_CHAPTER_TITLE_BYTES);
        if kept.len() < title.len() {
            self.truncated = true;
        }
        Some(Chapter {
            start_ms: start_ms.min(crate::MAX_DURATION_MS),
            title: kept.to_string(),
        })
    }

    /// Records where the chapters came from (call after adding them).
    pub(crate) fn chapter_source(&mut self, source: ChapterSource) {
        if !self.chapters.is_empty() {
            self.chapter_source = Some(source);
        }
    }

    /// Whether any chapters were found.
    pub(crate) fn has_chapters(&self) -> bool {
        !self.chapters.is_empty()
    }

    /// Notes that something was cut to fit the limits.
    pub(crate) fn mark_truncated(&mut self) {
        self.truncated = true;
    }

    /// Sets the cover unless one is already set.
    ///
    /// # Arguments
    ///
    /// * `picture` - The picture bytes.
    /// * `span` - Where they lie in the file, when stored as is.
    pub(crate) fn cover(&mut self, picture: &[u8], span: Option<ByteSpan>) {
        if self.cover.is_some() || picture.is_empty() {
            return;
        }
        let Ok(len) = u64::try_from(picture.len()) else {
            return;
        };
        self.cover = Some(EmbeddedCover {
            format: PictureFormat::sniff(picture),
            len,
            sha256: Sha256Digest(Sha256::digest(picture).into()),
            span: span.filter(|span| span.len == len),
        });
    }

    /// Adds a span to the metadata region.
    pub(crate) fn region(&mut self, span: ByteSpan) {
        if span.len > 0 {
            self.region.push(span);
        }
    }

    /// The record's streams: those a parser added, or for a container with
    /// one stream, that stream from [`Self::codec`] and [`Self::format`].
    /// Exactly one is the default: the first a parser marked, else the
    /// first.
    fn finish_streams(&mut self) -> Vec<AudioStream> {
        let mut streams = std::mem::take(&mut self.streams);
        if streams.is_empty() && self.codec.is_some() {
            // A container with one stream and no stream header (MP3,
            // FLAC) names the stream's language only in its tags.
            let language = self.first_value(&TagField::Language).map(str::to_owned);
            streams.push(sane_stream(AudioStream {
                track_ref: 0,
                language,
                name: None,
                role: StreamRole::Main,
                is_default: true,
                alt_group: None,
                codec: self.codec,
                format: self.format,
                bitrate_kbps: None,
                duration: self.duration,
                chapters: Vec::new(),
                plays_file_chapters: false,
            }));
        }
        let default = streams
            .iter()
            .position(|stream| stream.is_default)
            .unwrap_or(0);
        for (at, stream) in streams.iter_mut().enumerate() {
            stream.is_default = at == default;
            // Stable by start; equal starts keep file order.
            stream.chapters.sort_by_key(|chapter| chapter.start_ms);
        }
        streams
    }

    /// Hashes the region and returns the record.
    ///
    /// # Errors
    ///
    /// [`crate::cache::Miss::Need`] if a region span is not cached (parsers
    /// read every span they add, so this does not happen in practice).
    pub(crate) fn finish(mut self, src: &Source<'_>) -> Step<TagRecord> {
        self.region.sort();
        self.region.dedup();
        let mut hasher = Sha256::new();
        let mut len = 0u64;
        let mut covered_to = 0u64;
        for span in &self.region {
            // Overlapping spans (a box inside one already added) count once.
            let start = span.offset.max(covered_to);
            let Some(end) = span.end() else { continue };
            if start >= end {
                continue;
            }
            let bytes = src.bytes(start, end - start, "region")?;
            hasher.update((end - start).to_be_bytes());
            hasher.update(bytes);
            len = len.saturating_add(end - start);
            covered_to = end;
        }
        // Stable by start; equal starts keep file order.
        self.chapters.sort_by_key(|chapter| chapter.start_ms);
        if self.chapters.is_empty() {
            self.chapter_source = None;
        }
        let streams = self.finish_streams();
        Ok(TagRecord {
            container: self.container,
            entries: self.entries,
            chapters: self.chapters,
            chapter_source: self.chapter_source,
            duration: self
                .duration
                .filter(|duration| duration.ms <= crate::MAX_DURATION_MS),
            streams,
            cover: self.cover,
            region: RegionDigest {
                version: REGION_HASH_VERSION,
                sha256: Sha256Digest(hasher.finalize().into()),
                len,
            },
            truncated: self.truncated,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cut_keeps_whole_characters() {
        assert_eq!(cut("héllo", 2), "h");
        assert_eq!(cut("héllo", 3), "hé");
        assert_eq!(cut("abc", 10), "abc");
    }

    #[test]
    fn entries_enforce_limits() {
        let mut builder = RecordBuilder::new(Container::Mp3);
        builder.entry(TagField::Title, "");
        builder.entry(TagField::Title, "a\0b");
        builder.entries(&TagField::Genre, "x\0y");
        builder.entry(
            TagField::Native {
                id: "k".repeat(MAX_KEY_BYTES + 1),
            },
            "v",
        );
        assert!(builder.truncated);
        assert_eq!(builder.entries.len(), 3);
        assert_eq!(builder.entries[0].value, "a");
        builder.entry(TagField::Comment, &"é".repeat(MAX_VALUE_BYTES));
        assert_eq!(builder.entries[3].value.len(), MAX_VALUE_BYTES);
    }
}
