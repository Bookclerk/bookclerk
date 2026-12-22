//! The in-place remux writes what the two-file remux writes, without a
//! second copy of the title on disk.

// Test code: unwrap is fine here.
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};

use bookclerk_mp4::fixture::ProgressiveFixture;
use bookclerk_mp4::{
    remux_progressive, remux_progressive_in_place, write_progressive_m4b_in_place, CopySamples,
    Mp4Error, ProgressiveWriteInput, RemuxOptions, Result, SampleTransform, TrimRange,
};

/// Flips every payload byte, and refuses output sample `refuse`.
struct Flip {
    /// The sample to refuse, if any.
    refuse: Option<usize>,
}

impl SampleTransform for Flip {
    fn sample(&mut self, _track: usize, index: usize, payload: &mut [u8]) -> Result<()> {
        if self.refuse == Some(index) {
            return Err(Mp4Error::transform("refused"));
        }
        for byte in payload {
            *byte ^= 0xFF;
        }
        Ok(())
    }
}

/// Remuxes `input` both ways and checks the outputs are the same file.
fn same_both_ways(dir: &Path, input: &Path, opts: &RemuxOptions) {
    let (two, one) = (dir.join("two.m4b"), dir.join("one.m4b"));
    remux_progressive(input, &two, opts, &mut Flip { refuse: None }).unwrap();
    remux_progressive_in_place(input, &one, opts, &mut Flip { refuse: None }).unwrap();
    assert!(
        std::fs::read(&two).unwrap() == std::fs::read(&one).unwrap(),
        "both remuxes write the same bytes"
    );
    assert!(!input.exists(), "the input is used up");
    assert_eq!(leftovers(dir), Vec::<PathBuf>::new());
}

/// Half-moved files left in `dir`.
fn leftovers(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "rewriting"))
        .collect()
}

/// `count` payloads of `size` bytes, each filled with its own pattern.
fn payloads(count: usize, size: usize) -> Vec<Vec<u8>> {
    (0..count)
        .map(|i| {
            (0..size)
                .map(|b| u8::try_from((i * 31 + b) % 251).unwrap())
                .collect()
        })
        .collect()
}

/// The output's header is larger than the input's here (it reserves room
/// for tags), so payloads near the front move towards the end; with a
/// trimmed intro longer than that header, the rest move towards the start.
#[test]
fn a_file_is_remuxed_inside_itself_whichever_way_its_samples_move() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.m4a");
    let trims = [
        None,
        Some(TrimRange {
            start_ms: 300,
            end_ms: Some(2_000),
        }),
        // Drops far more bytes than the new header takes.
        Some(TrimRange {
            start_ms: 20_000,
            end_ms: None,
        }),
    ];
    for trim in trims {
        ProgressiveFixture {
            timescale: 1000,
            sample_duration: 100,
            samples_per_chunk: 4,
            chapter_track: true,
            ..ProgressiveFixture::default()
        }
        .with_samples(payloads(400, 40_000))
        .write(&input)
        .unwrap();
        same_both_ways(dir.path(), &input, &RemuxOptions { trim, track: None });
    }
}

/// Peak disk use is the larger of the two files: nothing but the one file
/// is there while samples move.
#[test]
fn an_in_place_remux_never_holds_a_second_copy() {
    /// Checks the folder's size as each sample passes.
    struct Watch {
        /// The folder remuxed in.
        dir: PathBuf,
        /// The most bytes it held.
        peak: u64,
    }
    impl SampleTransform for Watch {
        fn sample(&mut self, _track: usize, _index: usize, _payload: &mut [u8]) -> Result<()> {
            let held = std::fs::read_dir(&self.dir)?
                .map(|entry| entry.unwrap().metadata().unwrap().len())
                .sum();
            self.peak = self.peak.max(held);
            Ok(())
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.m4a");
    ProgressiveFixture::default()
        .with_samples(payloads(300, 40_000))
        .write(&input)
        .unwrap();
    let before = std::fs::metadata(&input).unwrap().len();
    let mut watch = Watch {
        dir: dir.path().to_path_buf(),
        peak: 0,
    };
    let output = dir.path().join("out.m4b");
    remux_progressive_in_place(&input, &output, &RemuxOptions::default(), &mut watch).unwrap();
    let after = std::fs::metadata(&output).unwrap().len();
    assert!(watch.peak <= before.max(after), "{} bytes", watch.peak);
}

/// Two audio tracks whose samples follow one another are in output order;
/// a file that names its tracks the other way round is not, and takes the
/// second file.
#[test]
fn tracks_out_of_file_order_go_through_a_second_file() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.m4a");
    ProgressiveFixture::default()
        .with_samples(payloads(12, 300))
        .with_more_audio(payloads(12, 200))
        .write(&input)
        .unwrap();
    same_both_ways(dir.path(), &input, &RemuxOptions::default());

    // Swap two samples' offsets, so output order is not file order.
    let sizes = [4u32; 3];
    let durations = [1024u32; 3];
    ProgressiveFixture::default()
        .with_samples(payloads(3, 4))
        .write(&input)
        .unwrap();
    let mp4 = bookclerk_mp4::parse_mp4(&input).unwrap();
    let at: Vec<u64> = mp4.audio.samples.iter().map(|s| s.offset).collect();
    let output = dir.path().join("swapped.m4b");
    let mut seen = Vec::new();
    write_progressive_m4b_in_place(
        &input,
        &output,
        ProgressiveWriteInput {
            moov_bytes: &mp4.moov_bytes,
            moov_file_start: mp4.moov.start,
            sample_entry_type_offset: mp4.audio.sample_entry_type_offset,
            audio_timescale: mp4.audio.timescale,
            mvhd_timescale: mp4.mvhd_timescale,
            sample_sizes: &sizes,
            durations: &durations,
        },
        &[at[1], at[0], at[2]],
        |i, payload| {
            seen.push((i, payload.to_vec()));
            Ok(())
        },
    )
    .unwrap();
    let plain = payloads(3, 4);
    assert_eq!(
        seen,
        [
            (0, plain[1].clone()),
            (1, plain[0].clone()),
            (2, plain[2].clone())
        ]
    );
    assert!(!input.exists());
    assert_eq!(
        bookclerk_mp4::parse_mp4(&output)
            .unwrap()
            .audio
            .samples
            .len(),
        3
    );
}

/// A sample table that names bytes past the end is refused with the file
/// untouched; a transform that refuses mid-move leaves no half-moved file.
#[test]
fn a_refused_file_is_kept_and_a_half_moved_one_is_not() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.m4a");
    let output = dir.path().join("out.m4b");
    let fixture = ProgressiveFixture::default().with_samples(payloads(8, 64));
    fixture.write(&input).unwrap();
    let whole = std::fs::read(&input).unwrap();
    std::fs::write(&input, &whole[..whole.len() - 40]).unwrap();
    let err =
        remux_progressive_in_place(&input, &output, &RemuxOptions::default(), &mut CopySamples)
            .unwrap_err();
    assert!(matches!(err, Mp4Error::Container(_)), "{err}");
    assert_eq!(std::fs::read(&input).unwrap().len(), whole.len() - 40);

    fixture.write(&input).unwrap();
    let mut refusing = Flip { refuse: Some(3) };
    remux_progressive_in_place(&input, &output, &RemuxOptions::default(), &mut refusing)
        .unwrap_err();
    assert!(!input.exists() && !output.exists());
    assert_eq!(leftovers(dir.path()), Vec::<PathBuf>::new());
}

/// Offsets that do not match the sizes are refused.
#[test]
fn an_offset_table_of_the_wrong_length_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.m4a");
    ProgressiveFixture::default()
        .with_samples(payloads(2, 16))
        .write(&input)
        .unwrap();
    let mp4 = bookclerk_mp4::parse_mp4(&input).unwrap();
    let err = write_progressive_m4b_in_place(
        &input,
        &dir.path().join("out.m4b"),
        ProgressiveWriteInput {
            moov_bytes: &mp4.moov_bytes,
            moov_file_start: mp4.moov.start,
            sample_entry_type_offset: mp4.audio.sample_entry_type_offset,
            audio_timescale: mp4.audio.timescale,
            mvhd_timescale: mp4.mvhd_timescale,
            sample_sizes: &[16, 16],
            durations: &[1024, 1024],
        },
        &[mp4.audio.samples[0].offset],
        |_, _| Ok(()),
    )
    .unwrap_err();
    assert!(matches!(err, Mp4Error::Container(_)), "{err}");
    assert!(input.exists());
}
