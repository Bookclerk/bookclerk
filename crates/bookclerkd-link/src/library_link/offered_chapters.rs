//! The chapters a copy offer carries beside its files.
//!
//! A branch may keep a store's audio exactly as delivered, and some stores
//! list a title's chapters without embedding them. Such audio, offered on
//! its own, would reach the library with no chapters at all, so an offer
//! also says what the store listed ([`OfferedFile::chapters`]). The library
//! uses the list only for audio that embeds none.

use bookclerk_library::{ChapterList, ChapterSourceKind, LibraryStore, COPY_RUNTIME_TOLERANCE_MS};
use bookclerk_node_proto::{offered_chapters_problem, CopyRole, OfferedChapter, OfferedFile};

/// The chapters a store listed for an edition, with the length of the
/// audio they were timed on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListedChapters {
    /// The chapters, in order; empty when no store listed any.
    chapters: Vec<OfferedChapter>,
    /// Length of that audio in milliseconds, when known.
    runtime_ms: Option<u64>,
}

impl ListedChapters {
    /// The newest chapter list a store gave `library` for `edition_id`.
    /// None when no store listed any, or when the list breaks an offer's
    /// limits: the copy is then offered without it.
    ///
    /// # Errors
    ///
    /// Returns an error when the library cannot be read.
    pub async fn read(library: &LibraryStore, edition_id: &str) -> anyhow::Result<Self> {
        let claims = library.chapter_claims(edition_id).await?;
        let Some(claim) = claims
            .iter()
            .find(|claim| claim.source_kind == ChapterSourceKind::Listing)
        else {
            return Ok(Self::default());
        };
        let list = library.chapter_list(&claim.digest).await?;
        Ok(Self::of(list.as_ref(), claim.runtime_ms))
    }

    /// `list`, timed on `runtime_ms` of audio, in an offer's shape.
    fn of(list: Option<&ChapterList>, runtime_ms: Option<u64>) -> Self {
        let chapters: Vec<OfferedChapter> = list
            .map(ChapterList::chapters)
            .unwrap_or_default()
            .iter()
            .map(|chapter| OfferedChapter {
                title: chapter.title.clone(),
                start_ms: chapter.start_ms,
            })
            .collect();
        if offered_chapters_problem(&chapters).is_some() {
            return Self::default();
        }
        Self {
            chapters,
            runtime_ms,
        }
    }

    /// Puts the chapters on the primary audio of `files`, unless its audio
    /// is known to run longer or shorter than the audio they were timed on
    /// by more than [`COPY_RUNTIME_TOLERANCE_MS`]: a copy whose intro or
    /// outro was cut has another timeline.
    pub fn put_on(self, files: &mut [OfferedFile]) {
        let fits = match (self.runtime_ms, running_ms(files)) {
            (Some(listed), Some(offered)) => listed.abs_diff(offered) <= COPY_RUNTIME_TOLERANCE_MS,
            _ => true,
        };
        if !fits {
            return;
        }
        if let Some(audio) = files.iter_mut().find(|file| file.role == CopyRole::Audio) {
            audio.chapters = self.chapters;
        }
    }
}

/// How long the audio of `files` runs, its parts end to end, in
/// milliseconds; `None` when one of them does not say.
fn running_ms(files: &[OfferedFile]) -> Option<u64> {
    files
        .iter()
        .filter(|file| matches!(file.role, CopyRole::Audio | CopyRole::Part))
        .try_fold(0u64, |total, file| {
            let streams = &file.probe.as_ref()?.streams;
            let stream = streams
                .iter()
                .find(|stream| stream.default)
                .or_else(|| streams.first())?;
            total.checked_add(stream.duration_ms?)
        })
}

#[cfg(test)]
mod tests {
    use bookclerk_library::{
        ChapterCheck, ChapterClaimWrite, ChapterInput, ChapterLanguage, ChapterSource, MarkerKind,
        NewBook,
    };
    use bookclerk_node_proto::{ProbeStream, UploadProbe};

    use super::*;

    /// An offered audio file running `duration_ms`.
    fn audio(name: &str, role: CopyRole, duration_ms: Option<u64>) -> OfferedFile {
        OfferedFile {
            name: name.into(),
            role,
            size: 10,
            sha256: "a".repeat(64),
            content_type: Some("audio/mpeg".into()),
            probe: Some(UploadProbe {
                bitrate_kbps: Some(64),
                lossless: false,
                source_store: None,
                streams: vec![ProbeStream {
                    track: 0,
                    language: None,
                    role: "main".into(),
                    default: true,
                    codec: None,
                    bitrate_kbps: None,
                    duration_ms,
                }],
            }),
            track: None,
            chapters: Vec::new(),
        }
    }

    /// A stored list of `count` chapters titled `title`, one second apart.
    fn list(count: usize, title: &str) -> ChapterList {
        let input = (0..count)
            .map(|n| ChapterInput {
                title: title.into(),
                start_ms: u64::try_from(n).unwrap() * 1000,
                depth: 0,
            })
            .collect();
        ChapterList::new(input, ChapterCheck::Strict).unwrap()
    }

    /// The chapters go on the primary audio when both timelines agree, or
    /// when one of them is unknown, and are left out otherwise.
    #[test]
    fn chapters_go_with_audio_of_their_length() {
        let on = |runtime: Option<u64>, second: Option<u64>| {
            let mut files = [
                audio("T - 02.mp3", CopyRole::Part, second),
                audio("T - 01.mp3", CopyRole::Audio, Some(60_000)),
            ];
            ListedChapters::of(Some(&list(2, "One")), runtime).put_on(&mut files);
            assert!(files[0].chapters.is_empty());
            files[1].chapters.len()
        };
        assert_eq!(on(Some(101_999), Some(40_000)), 2);
        assert_eq!(on(Some(97_000), Some(40_000)), 0);
        assert_eq!(on(Some(97_000), None), 2);
        assert_eq!(on(None, Some(40_000)), 2);
    }

    /// A list whose titles are longer than an offer takes is left out
    /// whole, so the offer itself still goes.
    #[test]
    fn a_list_too_large_to_offer_is_left_out() {
        let long = "x".repeat(512);
        assert_eq!(
            ListedChapters::of(Some(&list(200, &long)), None),
            ListedChapters::default()
        );
        assert_eq!(ListedChapters::of(None, Some(5)).chapters, Vec::new());
    }

    /// The store's own list is read, not one another source gave, and an
    /// edition no store listed chapters for offers none.
    #[tokio::test]
    async fn the_stores_list_is_the_one_offered() {
        let library = LibraryStore::from_connection(
            bookclerk_plugin_database_sqlite::open_memory()
                .await
                .unwrap(),
        );
        library
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .unwrap();
        let book = library
            .upsert_book(&NewBook::minimal("B0", "acct", "us", "Title"))
            .await
            .unwrap();
        let edition = library
            .edition_of_holding(&book.holding_id)
            .await
            .unwrap()
            .unwrap();
        let claim = |source, title: &str| ChapterClaimWrite {
            source,
            list: list(2, title),
            runtime_ms: Some(60_000),
            language: ChapterLanguage::Edition,
        };
        let parts = ChapterSource::PartNames {
            plugin: "plugin:audible".into(),
        };
        let store = ChapterSource::Listing {
            plugin: "plugin:audible".into(),
            kind: MarkerKind::Chapters,
        };
        library
            .record_chapter_claim(&edition, &claim(parts, "Part"))
            .await
            .unwrap();
        assert_eq!(
            ListedChapters::read(&library, &edition).await.unwrap(),
            ListedChapters::default()
        );
        library
            .record_chapter_claim(&edition, &claim(store, "From the store"))
            .await
            .unwrap();
        let read = ListedChapters::read(&library, &edition).await.unwrap();
        assert_eq!(
            read,
            ListedChapters::of(Some(&list(2, "From the store")), Some(60_000))
        );
        let mut files = [audio("T.mp3", CopyRole::Audio, Some(60_000))];
        read.put_on(&mut files);
        assert_eq!(files[0].chapters[1].start_ms, 1000);
        assert_eq!(files[0].chapters[1].title, "From the store");
    }
}
