//! Synthetic progressive MP4 files for tests.
//!
//! Behind the `fixtures` feature so it never reaches a release build. Tests in
//! this crate and in the store plugins both need real files to parse — a plugin
//! proving its decrypt round-trips through [`crate::remux_progressive`] needs
//! one that carries its sample entry — and a writer they share is one fewer
//! copy of ISO-BMFF layout to keep correct.

use std::io::Write;
use std::path::Path;

use crate::error::Result;

/// A progressive MP4 with one AAC audio track (or more, see
/// [`ProgressiveFixture::more_audio`]), described by its samples.
#[derive(Debug, Clone)]
pub struct ProgressiveFixture {
    /// Media timescale (ticks per second) of the audio track.
    pub timescale: u32,
    /// Duration of every sample, in timescale ticks.
    pub sample_duration: u32,
    /// Payload bytes of each sample, in track order.
    pub samples: Vec<Vec<u8>>,
    /// `stsd` sample entry type: `mp4a` for clear AAC, `aavd` for Audible's
    /// encrypted flavour, or anything else a reader should cope with.
    pub sample_entry: [u8; 4],
    /// How many samples each chunk holds. Must divide the sample count.
    pub samples_per_chunk: u32,
    /// Whether a chapter `text` track follows the audio track, referenced
    /// from it by `tref`/`chap`, with its one sample after the audio in
    /// `mdat`, as in Audible's downloads.
    pub chapter_track: bool,
    /// Further audio tracks after the first, each its own list of sample
    /// payloads, with the first track's timing and sample entry and the
    /// language `spa`. Their samples follow the first track's in `mdat`.
    pub more_audio: Vec<Vec<Vec<u8>>>,
    /// Chapter `text` tracks of the audio tracks' own, after the audio (and
    /// after [`Self::chapter_track`]'s), with ids from 1001 up. Their
    /// samples follow everything else in `mdat`.
    pub own_chapters: Vec<OwnChapters>,
}

/// A chapter `text` track of [`ProgressiveFixture::own_chapters`].
#[derive(Debug, Clone)]
pub struct OwnChapters {
    /// The audio tracks that name it, 0 for the first.
    pub audio: Vec<usize>,
    /// Each chapter's title and length in milliseconds, in order.
    pub chapters: Vec<(String, u32)>,
}

impl Default for ProgressiveFixture {
    fn default() -> Self {
        Self {
            timescale: 44_100,
            sample_duration: 1024,
            samples: Vec::new(),
            sample_entry: *b"mp4a",
            samples_per_chunk: 1,
            chapter_track: false,
            more_audio: Vec::new(),
            own_chapters: Vec::new(),
        }
    }
}

impl ProgressiveFixture {
    /// A fixture of `count` samples whose bytes are deterministic but distinct.
    ///
    /// # Arguments
    ///
    /// * `count` - Numeric `count` value for this call.
    ///
    /// # Returns
    ///
    /// Updated `Self` for chaining.
    #[must_use]
    pub fn with_generated_samples(count: usize) -> Self {
        let samples = (0..count)
            .map(|i| {
                // Sizes vary so a rebuilt stsz cannot accidentally pass with a
                // single size, and bytes vary so a misordered copy is visible.
                let len = 32 + (i % 7) * 8;
                (0..len).map(|b| (i as u8).wrapping_add(b as u8)).collect()
            })
            .collect();
        Self {
            samples,
            ..Self::default()
        }
    }

    /// Replace every sample payload, keeping the timing.
    ///
    /// # Arguments
    ///
    /// * `samples` - `samples` input for this call.
    ///
    /// # Returns
    ///
    /// Updated `Self` for chaining.
    #[must_use]
    pub fn with_samples(mut self, samples: Vec<Vec<u8>>) -> Self {
        self.samples = samples;
        self
    }

    /// Set the `stsd` sample entry type.
    ///
    /// # Arguments
    ///
    /// * `sample_entry` - `sample_entry` input for this call.
    ///
    /// # Returns
    ///
    /// Updated `Self` for chaining.
    #[must_use]
    pub fn with_sample_entry(mut self, sample_entry: &[u8; 4]) -> Self {
        self.sample_entry = *sample_entry;
        self
    }

    /// Adds a chapter `text` track after the audio track (see
    /// [`Self::chapter_track`]).
    ///
    /// # Returns
    ///
    /// Updated `Self` for chaining.
    #[must_use]
    pub fn with_chapter_track(mut self) -> Self {
        self.chapter_track = true;
        self
    }

    /// Adds an audio track after the first (see [`Self::more_audio`]).
    ///
    /// # Arguments
    ///
    /// * `samples` - The new track's sample payloads.
    ///
    /// # Returns
    ///
    /// Updated `Self` for chaining.
    #[must_use]
    pub fn with_more_audio(mut self, samples: Vec<Vec<u8>>) -> Self {
        self.more_audio.push(samples);
        self
    }

    /// Adds a chapter `text` track of its own for some of the audio tracks
    /// (see [`Self::own_chapters`]).
    ///
    /// # Arguments
    ///
    /// * `audio` - The audio tracks that name it, 0 for the first.
    /// * `chapters` - Each chapter's title and length in milliseconds.
    ///
    /// # Returns
    ///
    /// Updated `Self` for chaining.
    #[must_use]
    pub fn with_own_chapters(mut self, audio: &[usize], chapters: &[(&str, u32)]) -> Self {
        self.own_chapters.push(OwnChapters {
            audio: audio.to_vec(),
            chapters: chapters
                .iter()
                .map(|(title, ms)| ((*title).to_owned(), *ms))
                .collect(),
        });
        self
    }

    /// Duration of the whole track in milliseconds.
    #[must_use]
    pub fn duration_ms(&self) -> u64 {
        if self.timescale == 0 {
            return 0;
        }
        let ticks = u64::from(self.sample_duration) * self.samples.len() as u64;
        ticks * 1000 / u64::from(self.timescale)
    }

    /// Write the file. Payloads land in a single trailing `mdat`.
    ///
    /// # Arguments
    ///
    /// * `path` - Filesystem path involved in this operation.
    ///
    /// # Returns
    ///
    /// The successful result value for this operation.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying I/O, parse, network, or store operation fails.
    ///
    /// # Panics
    ///
    /// Panics when an internal invariant does not hold.
    pub fn write(&self, path: &Path) -> Result<()> {
        assert!(
            !self.samples.is_empty(),
            "fixture needs at least one sample"
        );
        assert!(self.samples_per_chunk > 0, "samples_per_chunk must be > 0");
        assert_eq!(
            self.samples.len() % self.samples_per_chunk as usize,
            0,
            "samples_per_chunk must divide the sample count"
        );

        for track in &self.more_audio {
            assert!(!track.is_empty(), "every audio track needs a sample");
            assert_eq!(
                track.len() % self.samples_per_chunk as usize,
                0,
                "samples_per_chunk must divide every track's sample count"
            );
        }

        let tracks: Vec<&[Vec<u8>]> = std::iter::once(self.samples.as_slice())
            .chain(self.more_audio.iter().map(Vec::as_slice))
            .collect();

        let ftyp = boxed(
            b"ftyp",
            &concat(&[b"isom", &0u32.to_be_bytes(), b"isom", b"iso2", b"mp41"]),
        );

        // moov length is independent of the offset *values*, so build it once
        // with placeholders to learn the payload start, then again for real.
        let placeholder: Vec<Vec<u32>> = tracks
            .iter()
            .map(|t| vec![0u32; t.len() / self.samples_per_chunk as usize])
            .collect();
        let sized_moov = self.build_moov(&tracks, &placeholder, 0);
        let mdat_payload_start = (ftyp.len() + sized_moov.len() + 8) as u32;

        let mut chunk_offsets = Vec::with_capacity(tracks.len());
        let mut offset = mdat_payload_start;
        for track in &tracks {
            let mut offsets = Vec::new();
            for chunk in track.chunks(self.samples_per_chunk as usize) {
                offsets.push(offset);
                offset += chunk.iter().map(|s| s.len() as u32).sum::<u32>();
            }
            chunk_offsets.push(offsets);
        }
        // The chapter sample, when there is one, follows the audio.
        let chapter_offset = offset;
        let moov = self.build_moov(&tracks, &chunk_offsets, chapter_offset);
        assert_eq!(moov.len(), sized_moov.len(), "moov length must be stable");

        let chapter_len = if self.chapter_track {
            CHAPTER_SAMPLE.len()
        } else {
            0
        };
        let payload_len: usize = tracks
            .iter()
            .flat_map(|t| t.iter())
            .map(Vec::len)
            .sum::<usize>()
            + chapter_len
            + self
                .own_chapters
                .iter()
                .map(|own| own.payload().len())
                .sum::<usize>();
        let path = crate::fs_path::validated(path)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut out = std::fs::File::create(&path)?;
        out.write_all(&ftyp)?;
        out.write_all(&moov)?;
        out.write_all(&((payload_len + 8) as u32).to_be_bytes())?;
        out.write_all(b"mdat")?;
        for sample in tracks.iter().flat_map(|t| t.iter()) {
            out.write_all(sample)?;
        }
        if self.chapter_track {
            out.write_all(&CHAPTER_SAMPLE)?;
        }
        for own in &self.own_chapters {
            out.write_all(&own.payload())?;
        }
        out.sync_all()?;
        Ok(())
    }

    /// Builds a minimal movie box (the `soun` tracks, then a chapter `text`
    /// track when asked for) for fixture MP4s used in tests.
    ///
    /// # Arguments
    ///
    /// * `tracks` - Each audio track's sample payloads, the first first.
    /// * `chunk_offsets` - Each audio track's chunk offsets.
    /// * `chapter_offset` - The file offset of the chapter sample.
    fn build_moov(
        &self,
        tracks: &[&[Vec<u8>]],
        chunk_offsets: &[Vec<u32>],
        chapter_offset: u32,
    ) -> Vec<u8> {
        let media_duration = u64::from(self.sample_duration) * self.samples.len() as u64;
        let movie_timescale = 1000u32;
        // The movie lasts as long as its longest audio track; the chapter
        // track still spans the first one.
        let longest = tracks.iter().map(|track| track.len()).max().unwrap_or(0);
        let movie_duration = if self.timescale == 0 {
            0
        } else {
            u64::from(self.sample_duration) * longest as u64 * 1000 / u64::from(self.timescale)
        };
        let chapter_id = tracks.len() as u32 + 1;

        let mvhd = boxed(
            b"mvhd",
            &concat(&[
                &0u32.to_be_bytes(),                    // version 0 + flags
                &0u32.to_be_bytes(),                    // creation time
                &0u32.to_be_bytes(),                    // modification time
                &movie_timescale.to_be_bytes(),         // timescale
                &(movie_duration as u32).to_be_bytes(), // duration
                &0x0001_0000u32.to_be_bytes(),          // rate 1.0
                &0x0100u16.to_be_bytes(),               // volume 1.0
                &[0u8; 2],                              // reserved
                &[0u8; 8],                              // reserved
                &UNITY_MATRIX,                          // matrix
                &[0u8; 24],                             // pre_defined
                &(chapter_id + 1).to_be_bytes(),        // next track id
            ]),
        );

        let mut traks = Vec::new();
        for (index, (track, offsets)) in tracks.iter().zip(chunk_offsets).enumerate() {
            let sizes: Vec<u32> = track
                .iter()
                .map(|s| u32::try_from(s.len()).expect("sample fits in u32"))
                .collect();
            let id = index as u32 + 1;
            // The first track is "und", the rest Spanish ("spa").
            let language: u16 = if index == 0 { 0x55c4 } else { 0x4e01 };
            let own = (1001u32..)
                .zip(&self.own_chapters)
                .find(|(_, own)| own.audio.contains(&index))
                .map(|(id, _)| id);
            let chapters = own.or((index == 0 && self.chapter_track).then_some(chapter_id));
            traks.push(self.audio_trak(id, &sizes, offsets, language, chapters));
        }
        let mut body = concat(&[
            &mvhd,
            &concat(&traks.iter().map(Vec::as_slice).collect::<Vec<_>>()),
        ]);
        if self.chapter_track {
            body.extend_from_slice(&self.chapter_trak(
                chapter_id,
                self.duration_ms(),
                &ChapterTable {
                    timescale: self.timescale,
                    sizes: vec![CHAPTER_SAMPLE.len() as u32],
                    durations: vec![media_duration as u32],
                    offset: chapter_offset,
                },
            ));
        }
        let mut offset = chapter_offset;
        if self.chapter_track {
            offset += CHAPTER_SAMPLE.len() as u32;
        }
        for (id, own) in (1001u32..).zip(&self.own_chapters) {
            let table = ChapterTable {
                timescale: 1000,
                sizes: own
                    .chapters
                    .iter()
                    .map(|(t, _)| t.len() as u32 + 2)
                    .collect(),
                durations: own.chapters.iter().map(|(_, ms)| *ms).collect(),
                offset,
            };
            offset += table.sizes.iter().sum::<u32>();
            let length = table.durations.iter().map(|ms| u64::from(*ms)).sum();
            body.extend_from_slice(&self.chapter_trak(id, length, &table));
        }
        boxed(b"moov", &body)
    }

    /// One `soun` track of the fixture.
    ///
    /// # Arguments
    ///
    /// * `id` - The track id.
    /// * `sizes` - Its sample sizes.
    /// * `chunk_offsets` - Its chunk offsets.
    /// * `language` - The packed ISO 639-2 code for `mdhd`.
    /// * `chapters` - The chapter track's id, when this track names it by
    ///   `tref`/`chap`.
    fn audio_trak(
        &self,
        id: u32,
        sizes: &[u32],
        chunk_offsets: &[u32],
        language: u16,
        chapters: Option<u32>,
    ) -> Vec<u8> {
        let media_duration = u64::from(self.sample_duration) * sizes.len() as u64;
        let movie_duration = if self.timescale == 0 {
            0
        } else {
            media_duration * 1000 / u64::from(self.timescale)
        };

        let tkhd = boxed(
            b"tkhd",
            &concat(&[
                &0x0000_0007u32.to_be_bytes(),          // version 0, enabled
                &0u32.to_be_bytes(),                    // creation time
                &0u32.to_be_bytes(),                    // modification time
                &id.to_be_bytes(),                      // track id
                &0u32.to_be_bytes(),                    // reserved
                &(movie_duration as u32).to_be_bytes(), // duration
                &[0u8; 8],                              // reserved
                &0u16.to_be_bytes(),                    // layer
                &0u16.to_be_bytes(),                    // alternate group
                &0x0100u16.to_be_bytes(),               // volume 1.0
                &[0u8; 2],                              // reserved
                &UNITY_MATRIX,
                &0u32.to_be_bytes(), // width
                &0u32.to_be_bytes(), // height
            ]),
        );

        let mdhd = boxed(
            b"mdhd",
            &concat(&[
                &0u32.to_be_bytes(),                    // version 0 + flags
                &0u32.to_be_bytes(),                    // creation time
                &0u32.to_be_bytes(),                    // modification time
                &self.timescale.to_be_bytes(),          // timescale
                &(media_duration as u32).to_be_bytes(), // duration
                &language.to_be_bytes(),                // language
                &0u16.to_be_bytes(),                    // pre_defined
            ]),
        );

        let hdlr = boxed(
            b"hdlr",
            &concat(&[
                &0u32.to_be_bytes(), // version + flags
                &0u32.to_be_bytes(), // pre_defined
                b"soun",             // handler type
                &[0u8; 12],          // reserved
                &[0u8; 1],           // empty name
            ]),
        );

        let smhd = boxed(
            b"smhd",
            &concat(&[
                &0u32.to_be_bytes(),
                &0u16.to_be_bytes(),
                &0u16.to_be_bytes(),
            ]),
        );
        // FullBox with flags = 1: the media lives in this same file.
        let url = boxed(b"url ", &0x0000_0001u32.to_be_bytes());
        let dref = boxed(
            b"dref",
            &concat(&[&0u32.to_be_bytes(), &1u32.to_be_bytes(), &url]),
        );
        let dinf = boxed(b"dinf", &dref);

        let stsd = boxed(
            b"stsd",
            &concat(&[
                &0u32.to_be_bytes(), // version + flags
                &1u32.to_be_bytes(), // entry count
                &self.sample_entry_box(),
            ]),
        );
        let stts = boxed(
            b"stts",
            &concat(&[
                &0u32.to_be_bytes(),
                &1u32.to_be_bytes(),
                &(sizes.len() as u32).to_be_bytes(),
                &self.sample_duration.to_be_bytes(),
            ]),
        );
        let stsc = boxed(
            b"stsc",
            &concat(&[
                &0u32.to_be_bytes(),
                &1u32.to_be_bytes(),
                &1u32.to_be_bytes(), // first chunk
                &self.samples_per_chunk.to_be_bytes(),
                &1u32.to_be_bytes(), // sample description index
            ]),
        );
        let mut stsz_body = concat(&[
            &0u32.to_be_bytes(),
            &0u32.to_be_bytes(), // per-sample sizes follow
            &(sizes.len() as u32).to_be_bytes(),
        ]);
        for size in sizes {
            stsz_body.extend_from_slice(&size.to_be_bytes());
        }
        let stsz = boxed(b"stsz", &stsz_body);
        let mut stco_body = concat(&[
            &0u32.to_be_bytes(),
            &(chunk_offsets.len() as u32).to_be_bytes(),
        ]);
        for offset in chunk_offsets {
            stco_body.extend_from_slice(&offset.to_be_bytes());
        }
        let stco = boxed(b"stco", &stco_body);

        let stbl = boxed(b"stbl", &concat(&[&stsd, &stts, &stsc, &stsz, &stco]));
        let minf = boxed(b"minf", &concat(&[&smhd, &dinf, &stbl]));
        let mdia = boxed(b"mdia", &concat(&[&mdhd, &hdlr, &minf]));
        match chapters {
            // The audio track names its chapter track the way Audible's do.
            Some(chapter_id) => {
                let tref = boxed(b"tref", &boxed(b"chap", &chapter_id.to_be_bytes()));
                boxed(b"trak", &concat(&[&tkhd, &tref, &mdia]))
            }
            None => boxed(b"trak", &concat(&[&tkhd, &mdia])),
        }
    }

    /// A `text` track holding the samples of `table`, in one chunk.
    ///
    /// # Arguments
    ///
    /// * `id` - The chapter track's id.
    /// * `movie_duration` - The track's length in movie ticks (ms).
    /// * `table` - Its samples.
    fn chapter_trak(&self, id: u32, movie_duration: u64, table: &ChapterTable) -> Vec<u8> {
        let media_duration: u32 = table.durations.iter().sum();
        let tkhd = boxed(
            b"tkhd",
            &concat(&[
                &0x0000_0007u32.to_be_bytes(),
                &0u32.to_be_bytes(),
                &0u32.to_be_bytes(),
                &id.to_be_bytes(), // track id
                &0u32.to_be_bytes(),
                &(movie_duration as u32).to_be_bytes(),
                &[0u8; 8],
                &0u16.to_be_bytes(),
                &0u16.to_be_bytes(),
                &0u16.to_be_bytes(),
                &[0u8; 2],
                &UNITY_MATRIX,
                &0u32.to_be_bytes(),
                &0u32.to_be_bytes(),
            ]),
        );
        let mdhd = boxed(
            b"mdhd",
            &concat(&[
                &0u32.to_be_bytes(),
                &0u32.to_be_bytes(),
                &0u32.to_be_bytes(),
                &table.timescale.to_be_bytes(),
                &media_duration.to_be_bytes(),
                &0x55c4u16.to_be_bytes(),
                &0u16.to_be_bytes(),
            ]),
        );
        let hdlr = boxed(
            b"hdlr",
            &concat(&[
                &0u32.to_be_bytes(),
                &0u32.to_be_bytes(),
                b"text",
                &[0u8; 12],
                &[0u8; 1],
            ]),
        );
        let url = boxed(b"url ", &0x0000_0001u32.to_be_bytes());
        let dinf = boxed(
            b"dinf",
            &boxed(
                b"dref",
                &concat(&[&0u32.to_be_bytes(), &1u32.to_be_bytes(), &url]),
            ),
        );
        // A bare `text` sample entry: reserved, data reference index.
        let entry = boxed(b"text", &concat(&[&[0u8; 6], &1u16.to_be_bytes()]));
        let stsd = boxed(
            b"stsd",
            &concat(&[&0u32.to_be_bytes(), &1u32.to_be_bytes(), &entry]),
        );
        let one = 1u32.to_be_bytes();
        let count = (table.sizes.len() as u32).to_be_bytes();
        let mut stts_body = concat(&[&0u32.to_be_bytes(), &count]);
        for duration in &table.durations {
            stts_body.extend_from_slice(&concat(&[&one, &duration.to_be_bytes()]));
        }
        let stts = boxed(b"stts", &stts_body);
        let stsc = boxed(
            b"stsc",
            &concat(&[&0u32.to_be_bytes(), &one, &one, &count, &one]),
        );
        let mut stsz_body = concat(&[&0u32.to_be_bytes(), &0u32.to_be_bytes(), &count]);
        for size in &table.sizes {
            stsz_body.extend_from_slice(&size.to_be_bytes());
        }
        let stsz = boxed(b"stsz", &stsz_body);
        let stco = boxed(
            b"stco",
            &concat(&[&0u32.to_be_bytes(), &one, &table.offset.to_be_bytes()]),
        );
        let stbl = boxed(b"stbl", &concat(&[&stsd, &stts, &stsc, &stsz, &stco]));
        let nmhd = boxed(b"nmhd", &0u32.to_be_bytes());
        let minf = boxed(b"minf", &concat(&[&nmhd, &dinf, &stbl]));
        let mdia = boxed(b"mdia", &concat(&[&mdhd, &hdlr, &minf]));
        boxed(b"trak", &concat(&[&tkhd, &mdia]))
    }

    /// An `AudioSampleEntry` with an `esds` carrying a stereo 44.1 kHz ASC.
    fn sample_entry_box(&self) -> Vec<u8> {
        // ES_Descriptor (0x03) → DecoderConfigDescriptor (0x04) → ASC (0x05).
        let asc: [u8; 2] = [0x12, 0x10]; // AAC LC, 44.1 kHz, stereo
        let dsi = concat(&[&[0x05u8, asc.len() as u8], &asc]);
        let dcd_body = concat(&[
            &[0x40u8, 0x15], // MPEG-4 audio, stream type
            &[0u8; 3],       // buffer size
            &[0u8; 8],       // max + avg bitrate
            &dsi,
        ]);
        let dcd = concat(&[&[0x04u8, dcd_body.len() as u8], &dcd_body]);
        let sl = [0x06u8, 0x01, 0x02];
        let es_body = concat(&[&1u16.to_be_bytes(), &[0u8], &dcd, &sl]);
        let es = concat(&[&[0x03u8, es_body.len() as u8], &es_body]);
        let esds = boxed(b"esds", &concat(&[&0u32.to_be_bytes(), &es]));

        let body = concat(&[
            &[0u8; 6],                        // reserved
            &1u16.to_be_bytes(),              // data reference index
            &[0u8; 8],                        // version / revision / vendor
            &2u16.to_be_bytes(),              // channel count
            &16u16.to_be_bytes(),             // sample size
            &0u16.to_be_bytes(),              // pre_defined
            &0u16.to_be_bytes(),              // reserved
            &(44_100u32 << 16).to_be_bytes(), // sample rate 16.16
            &esds,
        ]);
        boxed(&self.sample_entry, &body)
    }
}

impl OwnChapters {
    /// The track's samples, one after another: each a 16-bit length, then
    /// the title.
    fn payload(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (title, _) in &self.chapters {
            out.extend_from_slice(&(title.len() as u16).to_be_bytes());
            out.extend_from_slice(title.as_bytes());
        }
        out
    }
}

/// The samples of a fixture's chapter `text` track, contiguous in the file.
struct ChapterTable {
    /// Media timescale (ticks per second).
    timescale: u32,
    /// Each sample's size in bytes.
    sizes: Vec<u32>,
    /// Each sample's duration in timescale ticks.
    durations: Vec<u32>,
    /// The file offset of the first sample.
    offset: u32,
}

/// The one chapter sample of a fixture's `text` track: a 16-bit length,
/// then the title.
const CHAPTER_SAMPLE: [u8; 9] = [0, 7, b'C', b'h', b'a', b'p', b't', b'e', b'r'];

/// Identity 3×3 transformation matrix written into fixture `mvhd` / `tkhd` atoms.
const UNITY_MATRIX: [u8; 36] = [
    0x00, 0x01, 0x00, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 0x00, 0x01, 0x00, 0x00, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 0, 0, 0x40, 0x00, 0x00, 0x00,
];

/// Prefixes a 32-bit size and fourcc onto a fixture atom body.
fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(&((8 + body.len()) as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    out
}

/// Concatenates byte slices into one fixture atom payload.
fn concat(parts: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(parts.iter().map(|p| p.len()).sum());
    for part in parts {
        out.extend_from_slice(part);
    }
    out
}
