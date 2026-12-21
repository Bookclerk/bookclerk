//! One file per language for the copies that hold one audio stream.
//!
//! A delivery can carry an audio stream per language (and several
//! qualities of one). An M4B or `original` copy keeps them all, but an MP3
//! or Opus file holds one stream, so such a copy is written once per
//! language the delivery carries and the library keeps
//! (`output.languages`), each from that language's best stream (the audio
//! streams ADR, `docs/adr/audio-streams.md`, decision 3).
//!
//! [`plan_languages`] decides from the streams the tag reader found;
//! [`language_fetches`] copies each chosen stream out of its MP4 into a
//! file of its own, so the rest of packaging sees a delivery of one
//! stream.

use std::path::{Path, PathBuf};

use bookclerk_config::{CopyFormat, OutputLanguage};
use bookclerk_media::{FileRange, MediaJob, MediaPool};
use bookclerk_source::PlainFetch;
use bookclerk_tags::{AudioStream, Container, StreamRole};

/// The language label a stream with no language gets when it stands
/// beside streams that have one.
const UNDETERMINED: &str = "und";

/// One delivered file's streams, as the tag reader found them.
#[derive(Debug, Clone)]
pub(crate) struct DeliveredFile {
    /// The container the file was read as.
    pub container: Container,
    /// Its audio streams, in container order.
    pub streams: Vec<AudioStream>,
}

/// What a single-stream copy is made from in one language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LanguagePlan {
    /// The language the copy is named for (`<language>`), normalized;
    /// `None` when the delivery carries one language, so names stay as
    /// they were.
    pub language: Option<String>,
    /// The language the copy's audio is in, normalized, written to its
    /// tags whether or not its name says it; `None` when unknown or when
    /// the copy mixes languages.
    pub audio_language: Option<String>,
    /// For each delivered file, in order, the MP4 track id of the stream
    /// to copy out, or `None` when the file is used as it is (it holds
    /// that language's one stream).
    pub tracks: Vec<Option<u32>>,
}

/// True for the copy formats that hold one audio stream, which are made
/// once per language.
pub(crate) fn holds_one_stream(format: CopyFormat) -> bool {
    match format {
        CopyFormat::Mp3 | CopyFormat::Mp3Chapters | CopyFormat::Opus => true,
        CopyFormat::M4b | CopyFormat::Original => false,
    }
}

/// A stream's language, normalized; `None` when the file names none.
fn stream_language(stream: &AudioStream) -> Option<String> {
    let raw = stream.language.as_deref()?;
    Some(
        bookclerk_resolve::language::normalize_language(raw)
            .unwrap_or_else(|| raw.to_ascii_lowercase()),
    )
}

/// A configured language, normalized the way [`stream_language`] is.
fn kept_language(language: &OutputLanguage) -> String {
    bookclerk_resolve::language::normalize_language(language.as_str())
        .unwrap_or_else(|| language.as_str().to_owned())
}

/// The best of `candidates` to listen to: a reading (main or dub) before
/// commentary or description, then the file's default, then the highest
/// stated bitrate, then the first.
fn best<'a>(candidates: &[&'a AudioStream]) -> Option<&'a AudioStream> {
    let reading = |stream: &AudioStream| match stream.role {
        StreamRole::Main | StreamRole::Dub => true,
        StreamRole::Commentary | StreamRole::Description | StreamRole::Other => false,
    };
    let mut best: Option<&AudioStream> = None;
    for &stream in candidates {
        let better = best.is_none_or(|current| {
            let key = |s: &AudioStream| (reading(s), s.is_default, s.bitrate_kbps.unwrap_or(0));
            key(stream) > key(current)
        });
        if better {
            best = Some(stream);
        }
    }
    best
}

/// Decides which stream of each delivered file each single-stream copy is
/// made from.
///
/// # Arguments
///
/// * `files` - The delivered audio files, in order, with their streams.
/// * `keep` - The languages the library keeps (`output.languages`);
///   empty keeps every language.
///
/// # Returns
///
/// `None` when no file has more than one stream (the delivery is used as
/// it is), or when a file with several is not an MP4, whose streams this
/// cannot copy apart (the safety-net `original` copy keeps them).
/// Otherwise one plan per language, the default stream's language first:
/// each language every file carries, narrowed to `keep` when that leaves
/// any, else the default stream's language alone. When no language runs
/// through every file, one plan of each file's default stream.
pub(crate) fn plan_languages(
    files: &[DeliveredFile],
    keep: &[OutputLanguage],
) -> Option<Vec<LanguagePlan>> {
    if !files.iter().any(|file| file.streams.len() > 1) {
        return None;
    }
    if files
        .iter()
        .any(|file| file.streams.len() > 1 && file.container != Container::Mp4)
    {
        return None;
    }
    // Languages in the order the files name them, the default first.
    let mut languages: Vec<Option<String>> = Vec::new();
    for file in files {
        let mut ordered: Vec<&AudioStream> = file.streams.iter().collect();
        ordered.sort_by_key(|stream| !stream.is_default);
        for stream in ordered {
            let language = stream_language(stream);
            if !languages.contains(&language) {
                languages.push(language);
            }
        }
    }
    let mut plans: Vec<LanguagePlan> = languages
        .into_iter()
        .filter_map(|language| {
            let tracks = files
                .iter()
                .map(|file| {
                    let candidates: Vec<&AudioStream> = file
                        .streams
                        .iter()
                        .filter(|stream| stream_language(stream) == language)
                        .collect();
                    match (file.streams.len(), best(&candidates)) {
                        (1, Some(_)) => Some(None),
                        // A lone stream that names no language reads the
                        // same in every language.
                        (1, None) if file.streams[0].language.is_none() => Some(None),
                        (_, Some(stream)) => u32::try_from(stream.track_ref).ok().map(Some),
                        (_, None) => None,
                    }
                })
                .collect::<Option<Vec<Option<u32>>>>()?;
            Some(LanguagePlan {
                audio_language: language.clone(),
                language,
                tracks,
            })
        })
        .collect();
    if plans.is_empty() {
        // No language runs through every file (one part in English and
        // Spanish, the next in German and French): no copy can be one
        // language throughout, so it is made from each file's default
        // stream, as a player would play the delivery.
        let tracks = files
            .iter()
            .map(|file| match file.streams.as_slice() {
                [_] => Some(None),
                streams => streams
                    .iter()
                    .find(|stream| stream.is_default)
                    .or_else(|| streams.first())
                    .and_then(|stream| u32::try_from(stream.track_ref).ok())
                    .map(Some),
            })
            .collect::<Option<Vec<Option<u32>>>>()?;
        return Some(vec![LanguagePlan {
            language: None,
            audio_language: None,
            tracks,
        }]);
    }
    if !keep.is_empty() {
        let keep: Vec<String> = keep.iter().map(kept_language).collect();
        let kept: Vec<LanguagePlan> = plans
            .iter()
            .filter(|plan| plan.language.as_ref().is_some_and(|l| keep.contains(l)))
            .cloned()
            .collect();
        plans = if kept.is_empty() {
            plans.into_iter().take(1).collect()
        } else {
            kept
        };
    }
    if plans.len() == 1 {
        plans[0].language = None;
    } else {
        for plan in &mut plans {
            plan.language.get_or_insert_with(|| UNDETERMINED.to_owned());
        }
    }
    Some(plans)
}

/// A delivery as one language's single-stream copies see it.
#[derive(Debug, Clone)]
pub(crate) struct LanguageFetch {
    /// The language the copies are named for; `None` for a delivery of
    /// one language.
    pub language: Option<String>,
    /// The language the copies' audio is in, for their tags
    /// ([`LanguagePlan::audio_language`]).
    pub audio_language: Option<String>,
    /// The delivery with each file holding that language's stream alone.
    pub fetch: PlainFetch,
}

/// The delivered audio files of `fetch`, in the order
/// [`language_fetches`] rewrites them: every part, then the packaged M4B.
fn delivered_paths(fetch: &PlainFetch) -> Vec<&Path> {
    fetch
        .parts
        .iter()
        .map(|part| part.path.as_path())
        .chain(fetch.m4b_path.as_deref())
        .collect()
}

/// Reads the streams of each delivered file of `fetch`.
///
/// # Returns
///
/// `None` when any file cannot be read: the delivery is then used as it
/// is, as before streams were told apart.
pub(crate) async fn delivered_files(
    media: &MediaPool,
    fetch: &PlainFetch,
) -> Option<Vec<DeliveredFile>> {
    let mut files = Vec::new();
    for path in delivered_paths(fetch) {
        let len = tokio::fs::metadata(path).await.ok()?.len();
        let record = media.read_tags(len, &FileRange::new(path)).await.ok()?;
        files.push(DeliveredFile {
            container: record.container,
            streams: record.streams,
        });
    }
    Some(files)
}

/// Makes the delivery each language's single-stream copies are made from,
/// copying each chosen stream out of its MP4 under `work_dir`.
///
/// # Errors
///
/// A media job that fails: a stream that cannot be copied out stops the
/// copy rather than store another language under this one's name.
pub(crate) async fn language_fetches(
    media: &MediaPool,
    fetch: &PlainFetch,
    plans: &[LanguagePlan],
    work_dir: &Path,
) -> crate::error::Result<Vec<LanguageFetch>> {
    let sources: Vec<PathBuf> = delivered_paths(fetch)
        .into_iter()
        .map(Path::to_path_buf)
        .collect();
    let mut out = Vec::with_capacity(plans.len());
    for (at, plan) in plans.iter().enumerate() {
        let dir = work_dir.join(format!("stream-{at}"));
        tokio::fs::create_dir_all(&dir).await?;
        let mut paths = Vec::with_capacity(sources.len());
        for (index, (source, track)) in sources.iter().zip(&plan.tracks).enumerate() {
            let Some(track) = *track else {
                paths.push(source.clone());
                continue;
            };
            let output = dir.join(format!("{index}.m4b"));
            media
                .run(MediaJob::KeepStream {
                    input: source.clone(),
                    output: output.clone(),
                    track,
                })
                .await?;
            paths.push(output);
        }
        let mut one = fetch.clone();
        let mut paths = paths.into_iter();
        for part in &mut one.parts {
            if let Some(path) = paths.next() {
                part.path = path;
            }
        }
        if one.m4b_path.is_some() {
            one.m4b_path = paths.next();
        }
        out.push(LanguageFetch {
            language: plan.language.clone(),
            audio_language: plan.audio_language.clone(),
            fetch: one,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stream in `language` (`None` for none) with MP4 track id `id`.
    fn stream(id: u64, language: Option<&str>) -> AudioStream {
        AudioStream {
            track_ref: id,
            language: language.map(str::to_owned),
            name: None,
            role: StreamRole::Main,
            is_default: false,
            alt_group: Some(1),
            codec: None,
            format: bookclerk_tags::AudioFormat::default(),
            bitrate_kbps: None,
            duration: None,
            chapters: Vec::new(),
            plays_file_chapters: false,
        }
    }

    fn mp4(streams: Vec<AudioStream>) -> DeliveredFile {
        DeliveredFile {
            container: Container::Mp4,
            streams,
        }
    }

    fn keep(list: &str) -> Vec<OutputLanguage> {
        bookclerk_config::parse_output_languages(list).expect("languages")
    }

    #[test]
    fn a_delivery_of_one_stream_is_used_as_it_is() {
        let files = [mp4(vec![stream(1, Some("eng"))])];
        assert_eq!(plan_languages(&files, &[]), None);
    }

    #[test]
    fn each_language_gets_its_stream_the_default_first() {
        let mut spanish = stream(2, Some("spa"));
        spanish.is_default = true;
        let files = [mp4(vec![stream(1, Some("eng")), spanish])];
        let plans = plan_languages(&files, &[]).expect("plans");
        assert_eq!(
            plans,
            vec![
                LanguagePlan {
                    language: Some("es".into()),
                    audio_language: Some("es".into()),
                    tracks: vec![Some(2)],
                },
                LanguagePlan {
                    language: Some("en".into()),
                    audio_language: Some("en".into()),
                    tracks: vec![Some(1)],
                },
            ]
        );
        let only = plan_languages(&files, &keep("en-US")).expect("plans");
        assert_eq!(
            only,
            vec![LanguagePlan {
                language: None,
                audio_language: Some("en".into()),
                tracks: vec![Some(1)],
            }],
            "one language kept names no language, but its audio still says it"
        );
        let none_kept = plan_languages(&files, &keep("fr")).expect("plans");
        assert_eq!(none_kept[0].tracks, vec![Some(2)], "the default stands");
    }

    #[test]
    fn the_best_reading_of_a_language_is_chosen() {
        let mut commentary = stream(1, Some("en"));
        commentary.role = StreamRole::Commentary;
        commentary.bitrate_kbps = Some(320);
        let mut low = stream(2, Some("en"));
        low.bitrate_kbps = Some(64);
        let mut high = stream(3, Some("en"));
        high.bitrate_kbps = Some(128);
        let files = [mp4(vec![commentary, low, high])];
        assert_eq!(
            plan_languages(&files, &[]),
            Some(vec![LanguagePlan {
                language: None,
                audio_language: Some("en".into()),
                tracks: vec![Some(3)],
            }])
        );
    }

    #[test]
    fn a_language_some_part_lacks_is_not_written() {
        let files = [
            mp4(vec![stream(1, Some("en")), stream(2, Some("de"))]),
            mp4(vec![stream(1, Some("en"))]),
            mp4(vec![stream(5, None)]),
        ];
        assert_eq!(
            plan_languages(&files, &[]),
            Some(vec![LanguagePlan {
                language: None,
                audio_language: Some("en".into()),
                tracks: vec![Some(1), None, None],
            }])
        );
    }

    #[test]
    fn parts_sharing_no_language_play_their_default_streams() {
        let mut german = stream(4, Some("de"));
        german.is_default = true;
        let files = [
            mp4(vec![stream(1, Some("en")), stream(2, Some("es"))]),
            mp4(vec![stream(3, Some("fr")), german]),
            mp4(vec![stream(5, Some("it"))]),
        ];
        assert_eq!(
            plan_languages(&files, &keep("en")),
            Some(vec![LanguagePlan {
                language: None,
                audio_language: None,
                tracks: vec![Some(1), Some(4), None],
            }])
        );
    }

    #[test]
    fn a_stream_with_no_language_beside_others_is_undetermined() {
        let files = [mp4(vec![stream(1, None), stream(2, Some("fr"))])];
        let plans = plan_languages(&files, &[]).expect("plans");
        let labels: Vec<_> = plans.iter().map(|p| p.language.clone()).collect();
        assert_eq!(labels, vec![Some("und".into()), Some("fr".into())]);
        assert_eq!(
            plans[0].audio_language, None,
            "`und` is never written as a tag"
        );
    }

    #[test]
    fn streams_outside_an_mp4_are_left_together() {
        let files = [DeliveredFile {
            container: Container::Ogg,
            streams: vec![stream(1, Some("en")), stream(2, Some("fr"))],
        }];
        assert_eq!(plan_languages(&files, &[]), None);
    }

    /// A media pool that runs jobs in this process.
    fn in_process() -> MediaPool {
        MediaPool::new(bookclerk_media::MediaPoolConfig {
            confinement: bookclerk_media::Confinement::Off,
            ..bookclerk_media::MediaPoolConfig::default()
        })
    }

    /// A fetch of `parts`, with `m4b` as its packaged M4B.
    fn fetch_of(parts: &[&Path], m4b: Option<&Path>) -> PlainFetch {
        PlainFetch {
            parts: parts
                .iter()
                .map(|path| bookclerk_source::PlainAudioPart {
                    path: path.to_path_buf(),
                    title: None,
                    duration_ms: None,
                })
                .collect(),
            m4b_path: m4b.map(Path::to_path_buf),
            cover_path: None,
            chapters: Vec::new(),
            chapter_kind: bookclerk_source::ChapterKind::Unknown,
            pdf_url: None,
            store_records: Default::default(),
            timeline_cut: Default::default(),
        }
    }

    #[tokio::test]
    async fn each_language_reads_its_own_copy_of_each_file() {
        let media = in_process();
        let tmp = tempfile::tempdir().expect("tempdir");
        let two = tmp.path().join("two.m4b");
        bookclerk_mp4::fixture::ProgressiveFixture::with_generated_samples(4)
            .with_more_audio(vec![vec![5; 6]; 2])
            .write(&two)
            .expect("fixture");
        let one = tmp.path().join("one.m3");
        std::fs::write(&one, b"kept as it is").expect("write");
        let fetch = fetch_of(&[&one], Some(&two));

        let files = delivered_files(&media, &fetch_of(&[], Some(&two)))
            .await
            .expect("read");
        assert_eq!(files[0].streams.len(), 2);
        assert!(
            delivered_files(&media, &fetch).await.is_none(),
            "a file the tag reader cannot read leaves the delivery as it is"
        );

        let plans = [
            LanguagePlan {
                language: Some("und".into()),
                audio_language: None,
                tracks: vec![None, Some(1)],
            },
            LanguagePlan {
                language: Some("es".into()),
                audio_language: Some("es".into()),
                tracks: vec![None, Some(2)],
            },
        ];
        let work = tmp.path().join("work");
        let by_language = language_fetches(&media, &fetch, &plans, &work)
            .await
            .expect("copied out");
        assert_eq!(by_language.len(), 2);
        for (at, language) in by_language.iter().enumerate() {
            assert_eq!(language.language, plans[at].language);
            assert_eq!(language.audio_language, plans[at].audio_language);
            assert_eq!(language.fetch.parts[0].path, one, "used as it is");
            let m4b = language.fetch.m4b_path.as_deref().expect("m4b");
            assert!(m4b.starts_with(&work));
            let kept = bookclerk_mp4::parse_mp4(m4b).expect("parse");
            assert_eq!(kept.audio.track_id, plans[at].tracks[1]);
            assert!(kept.more_audio.is_empty());
        }

        let missing = [LanguagePlan {
            language: None,
            audio_language: None,
            tracks: vec![None, Some(9)],
        }];
        assert!(language_fetches(&media, &fetch, &missing, &work)
            .await
            .is_err());
    }

    #[test]
    fn only_single_stream_formats_are_made_per_language() {
        assert!(holds_one_stream(CopyFormat::Mp3));
        assert!(holds_one_stream(CopyFormat::Mp3Chapters));
        assert!(holds_one_stream(CopyFormat::Opus));
        assert!(!holds_one_stream(CopyFormat::M4b));
        assert!(!holds_one_stream(CopyFormat::Original));
    }
}
