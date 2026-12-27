//! Tests for [`super`]: formats, track choice, seeking and damaged files.

// Test code: a fixture that does not decode is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use crate::decode::{decode_pcm_bytes, OutChannels, PcmFormat, Primed};
use crate::fixtures;

/// All of `bytes` decoded to `out`.
fn decode(bytes: &[u8], out: OutChannels) -> (PcmFormat, Vec<i16>) {
    let mut all = Vec::new();
    let format = decode_pcm_bytes(bytes.to_vec(), out, |_, pcm| {
        all.extend_from_slice(pcm);
        Ok(())
    })
    .expect("decode");
    (format, all)
}

/// The pitch of `pcm` in Hz, from how often it rises through zero.
fn pitch(pcm: &[i16], rate: u32) -> f64 {
    let rises = pcm.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count();
    rises as f64 * f64::from(rate) / pcm.len() as f64
}

/// Decodes `bytes` in mono from `ms` on.
///
/// # Returns
///
/// Where the reader said it landed, in samples, and the audio from there.
fn decode_from(bytes: &[u8], ms: u64) -> (i64, Vec<i16>) {
    let mut opened = open_audio(Box::new(Cursor::new(bytes.to_vec())), true).unwrap();
    let to = SeekTo::Time {
        time: Time::from_millis_u64(ms),
        track_id: Some(opened.track_id),
    };
    let seeked = opened.format.seek(SeekMode::Accurate, to).expect("seek");
    assert_eq!(seeked.track_id, opened.track_id);
    opened.decoder.reset();
    opened.primed = Primed::default();
    let mut all = Vec::new();
    opened
        .decode_each(OutChannels::Mono, |pcm| {
            all.extend_from_slice(pcm);
            Ok(())
        })
        .expect("decode");
    (seeked.actual_ts.get(), all)
}

/// How many samples later than `at` in `whole` the start of `part` is.
fn drift(whole: &[i16], at: usize, part: &[i16]) -> i64 {
    let window = &part[..2_000.min(part.len())];
    (-3_000i64..=3_000)
        .filter_map(|shift| {
            let from = usize::try_from(i64::try_from(at).unwrap() + shift).ok()?;
            let there = whole.get(from..from + window.len())?;
            let error: i64 = window
                .iter()
                .zip(there)
                .map(|(a, b)| (i64::from(*a) - i64::from(*b)).pow(2))
                .sum();
            Some((error, shift))
        })
        .min()
        .expect("audio there")
        .1
}

#[test]
fn every_format_decodes_through_the_decode_front() {
    let amr_nb = fixtures::amr_nb();
    let amr_wb = fixtures::amr_wb();
    for (name, bytes, rate, channels) in [
        ("wmav2", fixtures::WMAV2, 44_100, 2),
        ("wmav1", fixtures::WMAV1, 44_100, 1),
        ("ac3", fixtures::AC3, 48_000, 2),
        ("eac3", fixtures::EAC3, 48_000, 2),
        // From the packets of Symphonia's MP4 reader.
        ("eac3 in mp4", fixtures::EAC3_MP4, 48_000, 2),
        ("amr-nb", &amr_nb[..], 8_000, 1),
        ("amr-wb", &amr_wb[..], 16_000, 1),
        // A track Symphonia's MP4 reader cannot name.
        ("amr-wb in 3gp", fixtures::AMR_WB_3GP, 16_000, 1),
    ] {
        let (format, pcm) = decode(bytes, OutChannels::SourceUpToStereo);
        let want = PcmFormat {
            sample_rate: rate,
            channels,
        };
        assert_eq!(format, want, "{name}");
        let frames = pcm.len() / usize::from(channels);
        let seconds = frames as f64 / f64::from(rate);
        assert!((0.4..0.7).contains(&seconds), "{name}: {seconds} s");
        let peak = pcm.iter().map(|s| s.unsigned_abs()).max().unwrap();
        assert!(peak > 1_600, "{name}: peak {peak}");
    }
}

#[test]
fn a_wma_file_converts_to_mp3() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("book.wma");
    std::fs::write(&input, fixtures::WMAV2).unwrap();
    let output = dir.path().join("book.mp3");
    let lame = bookclerk_config::LameConfig::default();
    crate::mp3::encode_to_mp3_native(&input, &output, &lame, None, None).expect("encode");
    assert!(std::fs::metadata(&output).unwrap().len() > 1_000);
}

#[test]
fn surround_sound_folds_to_its_own_sides() {
    // Four channels are 3/1 as often as 2/2: only the header tells.
    for file in [
        fixtures::AC3_SURROUND,
        fixtures::AC3_QUAD,
        fixtures::EAC3_QUAD_MP4,
    ] {
        let (format, pcm) = decode(file, OutChannels::SourceUpToStereo);
        assert_eq!(format.channels, 2);
        let side = |at: usize| -> Vec<i16> {
            // Past the encoder's fade-in.
            pcm.as_chunks::<2>()
                .0
                .iter()
                .skip(2_000)
                .take(9_600)
                .map(|f| f[at])
                .collect()
        };
        assert!((pitch(&side(0), 48_000) - 500.0).abs() < 20.0);
        assert!((pitch(&side(1), 48_000) - 1_500.0).abs() < 20.0);
    }
}

/// karbon-audio alone would read the first track.
#[test]
fn the_default_track_is_the_one_decoded() {
    let (_, pcm) = decode(fixtures::AC3_TWO_TRACKS, OutChannels::Mono);
    let heard = pitch(&pcm[4_000..16_000], 48_000);
    assert!((heard - 1_760.0).abs() < 40.0, "{heard} Hz");
}

#[test]
fn a_seek_lands_on_the_moment_asked_for() {
    for (name, bytes, rate) in [
        ("wma", fixtures::WMA_SWEEP, 22_050),
        ("eac3 in mp4", fixtures::EAC3_SWEEP_MP4, 48_000),
    ] {
        let (_, whole) = decode(bytes, OutChannels::Mono);
        for ms in [0, 200, 1_000, 2_345, 4_000, 5_500] {
            let (at, part) = decode_from(bytes, ms);
            let at = usize::try_from(at).unwrap();
            assert_eq!(at, usize::try_from(ms * rate / 1000).unwrap(), "{name}");
            let off = drift(&whole, at, &part);
            // ASF times its packets in whole milliseconds.
            let millisecond = i64::try_from(rate / 1000).unwrap() + 1;
            assert!(
                off.abs() <= millisecond,
                "{name} at {ms} ms: {off} samples off"
            );
        }
    }
}

/// The first audio after a seek is already right, not the decoder warming up.
#[test]
fn a_seek_starts_with_settled_audio() {
    for (name, bytes, rate) in [
        ("wma", fixtures::WMA_SWEEP, 22_050usize),
        ("eac3 in mp4", fixtures::EAC3_SWEEP_MP4, 48_000),
    ] {
        let (_, whole) = decode(bytes, OutChannels::Mono);
        let (at, part) = decode_from(bytes, 3_000);
        let at = usize::try_from(at).unwrap();
        let from = usize::try_from(i64::try_from(at).unwrap() + drift(&whole, at, &part)).unwrap();
        let worst = part[..rate / 10]
            .iter()
            .zip(&whole[from..])
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(worst < 200, "{name}: off by up to {worst}");
    }
}

/// Past the end there is nothing to play, and no error or endless loop.
#[test]
fn a_seek_past_the_end_ends() {
    for bytes in [fixtures::WMA_SWEEP, fixtures::EAC3_SWEEP_MP4, fixtures::AC3] {
        let mut opened = open_audio(Box::new(Cursor::new(bytes.to_vec())), true).unwrap();
        let to = SeekTo::Time {
            time: Time::from_millis_u64(3_600_000),
            track_id: Some(opened.track_id),
        };
        if opened.format.seek(SeekMode::Accurate, to).is_ok() {
            assert!(matches!(opened.format.next_packet(), Ok(None) | Err(_)));
        }
    }
}

/// Every cut and many flipped bytes end in audio or an error, never a panic.
#[test]
fn damaged_files_fail_cleanly() {
    let amr = fixtures::amr_nb();
    for whole in [
        fixtures::WMAV2,
        fixtures::WMAV1,
        fixtures::AC3,
        fixtures::EAC3_MP4,
        fixtures::AMR_WB_3GP,
        &amr[..],
    ] {
        for step in 0..40 {
            let at = whole.len() * step / 40;
            let mut flipped = whole.to_vec();
            flipped[at] ^= 0xff;
            for bytes in [whole[..at].to_vec(), flipped] {
                let _ = decode_pcm_bytes(bytes, OutChannels::Mono, |_, _| Ok(()));
            }
        }
    }
}

#[test]
fn bytes_that_are_no_audio_are_refused() {
    let mut asf = HEADER_OBJECT.to_vec();
    asf.extend_from_slice(&[0xff; 200]);
    for bytes in [asf, b"#!AMR\n".to_vec(), b"\x0b\x77".to_vec(), vec![0; 64]] {
        assert!(decode_pcm_bytes(bytes, OutChannels::Mono, |_, _| Ok(())).is_err());
    }
}

/// Every channel count the decoder can report has one speaker per channel.
#[test]
fn layouts_name_as_many_channels_as_there_are() {
    for count in 1..=16u16 {
        assert_eq!(layout(count, None).count(), usize::from(count));
        // As with channels a dependent frame adds: not what the header says.
        let stated = Position::FRONT_LEFT | Position::FRONT_RIGHT;
        assert_eq!(layout(count, Some(stated)).count(), usize::from(count));
    }
    let stated = Position::FRONT_LEFT | Position::REAR_RIGHT;
    assert_eq!(layout(2, Some(stated)), Channels::Positioned(stated));
}

/// A video before the sound neither hides it nor lends it its id.
#[test]
fn amr_after_a_video_is_found_by_its_own_id() {
    let mut source = SharedSource::new(Box::new(Cursor::new(fixtures::AMR_VIDEO_FIRST)));
    assert_eq!(fallback_track(&mut source), Some(2));
    let (format, pcm) = decode(fixtures::AMR_VIDEO_FIRST, OutChannels::Mono);
    assert_eq!(format.sample_rate, 16_000);
    assert_eq!(pcm, decode(fixtures::AMR_WB_3GP, OutChannels::Mono).1);
    let opened = open_audio(Box::new(Cursor::new(fixtures::AMR_VIDEO_FIRST)), true).unwrap();
    assert_eq!(opened.track_id, 2);
    // Nothing in it Symphonia is the one to play is handed over.
    let mut aac = fixtures::AMR_VIDEO_FIRST.to_vec();
    let at = aac.windows(4).position(|kind| kind == b"sawb").unwrap();
    aac[at..at + 4].copy_from_slice(b"mp4a");
    assert_eq!(
        fallback_track(&mut SharedSource::new(Box::new(Cursor::new(aac)))),
        None
    );
}

/// The audio must not go on with channels missing or as noise.
#[test]
fn audio_that_changes_its_layout_fails() {
    for (first, then) in [
        (fixtures::AC3, fixtures::AC3_SURROUND),
        (fixtures::AC3_SURROUND, fixtures::AC3),
    ] {
        // Long enough that opening does not see the change.
        let both = [first.repeat(60), then.to_vec()].concat();
        let mut frames = 0;
        let err = decode_pcm_bytes(both, OutChannels::Mono, |_, pcm| {
            frames += pcm.len();
            Ok(())
        })
        .unwrap_err();
        assert!(frames > 48_000, "{frames} before the change");
        assert!(
            err.to_string()
                .contains("changes its sample rate or channels"),
            "{err}"
        );
    }
    // Right at the start it does not open.
    let both = [fixtures::AC3, fixtures::AC3_SURROUND].concat();
    let err = decode_pcm_bytes(both, OutChannels::Mono, |_, _| Ok(())).unwrap_err();
    assert!(
        err.to_string()
            .contains("changes its sample rate or channels"),
        "{err}"
    );
}

/// Where the `nth` frame of the E-AC-3 stream in `mp4` starts.
fn eac3_frame(mp4: &[u8], nth: usize) -> usize {
    let starts = mp4.windows(3).enumerate();
    starts
        .filter(|(_, bytes)| bytes[..2] == [0x0B, 0x77] && bytes[2] < 8)
        .nth(nth)
        .expect("that many frames")
        .0
}

/// A frame cannot be decoded, the book around it still can.
#[test]
fn a_damaged_frame_does_not_stop_a_start_or_a_seek() {
    let whole = decode(fixtures::EAC3_SWEEP_MP4, OutChannels::Mono).1;
    for nth in [0, 1, 2] {
        let mut damaged = fixtures::EAC3_SWEEP_MP4.to_vec();
        damaged[eac3_frame(fixtures::EAC3_SWEEP_MP4, nth)] ^= 0xFF;
        let part = decode(&damaged, OutChannels::Mono).1;
        assert!(part.len() + 3 * 1_536 >= whole.len(), "{nth}");
        assert!(part.len() < whole.len(), "{nth}");
    }
    // Decoding starts 500 ms, 15 frames, before the target.
    let ms = 3_000;
    for nth in 76..84 {
        let mut damaged = fixtures::EAC3_SWEEP_MP4.to_vec();
        damaged[eac3_frame(fixtures::EAC3_SWEEP_MP4, nth)] ^= 0xFF;
        let (at, part) = decode_from(&damaged, ms);
        assert_eq!(at, 144_000, "{nth}");
        // A frame lost on the way there is not made up for.
        let off = drift(&whole, 144_000, &part);
        assert!([0, 1_536].contains(&off), "{nth}: {off} samples off");
    }
}

/// An EBML element.
fn element(id: &[u8], body: &[u8]) -> Vec<u8> {
    let mut bytes = id.to_vec();
    bytes.extend((body.len() as u64 | 1 << 56).to_be_bytes());
    bytes.extend(body);
    bytes
}

/// A Matroska file without an index: `frames`, 32 ms each.
fn cueless(frames: &[&[u8]]) -> Vec<u8> {
    let kind = [
        element(&[0x42, 0x82], b"matroska"),
        element(&[0x42, 0x87], &[4]),
        element(&[0x42, 0x85], &[2]),
    ];
    let info = [
        element(&[0x2A, 0xD7, 0xB1], &1_000_000u32.to_be_bytes()),
        element(&[0x4D, 0x80], b"test"),
        element(&[0x57, 0x41], b"test"),
    ];
    let track = [
        element(&[0xD7], &[1]),
        element(&[0x73, 0xC5], &[1]),
        element(&[0x83], &[2]),
        element(&[0x86], b"A_AC3"),
        element(
            &[0xE1],
            &[
                element(&[0xB5], &48_000f64.to_be_bytes()),
                element(&[0x9F], &[2]),
            ]
            .concat(),
        ),
    ];
    let mut segment = element(&[0x15, 0x49, 0xA9, 0x66], &info.concat());
    let tracks = element(&[0xAE], &track.concat());
    segment.extend(element(&[0x16, 0x54, 0xAE, 0x6B], &tracks));
    for (nth, frames) in frames.chunks(30).enumerate() {
        let mut cluster = element(&[0xE7], &(nth as u32 * 960).to_be_bytes());
        for (at, frame) in frames.iter().enumerate() {
            let mut block = vec![0x81];
            block.extend((at as u16 * 32).to_be_bytes());
            block.push(0x80);
            block.extend(*frame);
            cluster.extend(element(&[0xA3], &block));
        }
        segment.extend(element(&[0x1F, 0x43, 0xB6, 0x75], &cluster));
    }
    let mut file = element(&[0x1A, 0x45, 0xDF, 0xA3], &kind.concat());
    file.extend(element(&[0x18, 0x53, 0x80, 0x67], &segment));
    file
}

/// Opening has read far ahead, and the container cannot go back.
#[test]
fn a_seek_goes_back_in_a_file_without_an_index() {
    let len = fixtures::AC3.len() / 16;
    let (frames, _) = fixtures::AC3.as_chunks::<384>();
    assert_eq!(len, 384, "sixteen frames");
    // 64 seconds: more than the decoder reads when it opens.
    let frames: Vec<&[u8]> = frames.iter().cycle().take(2_000).map(|f| &f[..]).collect();
    let file = cueless(&frames);
    let whole = decode(&file, OutChannels::Mono).1.len();
    assert_eq!(whole, 2_000 * 1_536);
    let mut opened = open_audio(Box::new(Cursor::new(file)), true).unwrap();
    for ms in [2_000, 40_000, 63_000, 1_000, 5_000] {
        assert_eq!(opened.seek(ms).expect("seek"), ms);
        let mut left = 0;
        let mut blocks = 0;
        opened
            .decode_while(OutChannels::Mono, |pcm| {
                left += pcm.len();
                blocks += 1;
                // Not to the end every time: that opens the file again too.
                Ok(ms % 2_000 == 0 || blocks < 10)
            })
            .expect("decode");
        if ms % 2_000 == 0 {
            assert_eq!(left, whole - usize::try_from(ms).unwrap() * 48, "{ms}");
        }
    }
}

/// A decoder that gives `blocks` and says which packet it read for each.
struct Scripted {
    /// Frames of each block and the packet read last by then.
    blocks: VecDeque<(usize, u64)>,
    /// Where the packet is told.
    last: Arc<AtomicU64>,
    /// Silence.
    planes: [Vec<f32>; 1],
}

impl AudioDecoder for Scripted {
    fn spec(&self) -> AudioSpec {
        AudioSpec {
            sample_rate: 44_100,
            channels: 1,
            format: SampleFormat::Float,
        }
    }

    fn total_frames(&self) -> Option<u64> {
        None
    }

    fn next_block(&mut self) -> std::io::Result<Option<AudioBlock<'_>>> {
        let Some((frames, packet)) = self.blocks.pop_front() else {
            return Ok(None);
        };
        self.last.store(packet, Ordering::Relaxed);
        self.planes[0].resize(frames, 0.0);
        Ok(Some(AudioBlock {
            spec: self.spec(),
            frames,
            planes: AudioPlanes::Float(&self.planes),
        }))
    }

    fn seek(&mut self, _: u64) -> std::io::Result<u64> {
        unreachable!("a new decoder is opened instead")
    }
}

/// Packets of 8,000 samples: the decoder drops some of the first ones.
#[test]
fn samples_a_decoder_drops_are_counted() {
    let run = |blocks: &[(usize, u64)]| {
        let last = Arc::new(AtomicU64::new(0));
        let mut decoder = Scripted {
            blocks: blocks.iter().copied().collect(),
            last: Arc::clone(&last),
            planes: [Vec::new()],
        };
        let (start, ready) = settle(&mut decoder, &last, |packet| {
            // Packet 13 does not say.
            Ok((packet != 13).then_some(packet * 8_000))
        })
        .unwrap();
        (start, ready.len(), decoder.blocks.len())
    };
    // From packet 10 whole; without its first frame; only from the next on.
    assert_eq!(
        run(&[(8_000, 10), (8_000, 11), (8_000, 12)]),
        (Some(80_000), 2, 1)
    );
    assert_eq!(run(&[(6_000, 10), (8_000, 11)]), (Some(82_000), 2, 0));
    assert_eq!(
        run(&[(2_000, 11), (3_000, 11), (8_000, 12)]),
        (Some(91_000), 3, 0)
    );
    // A packet that does not say is passed over.
    assert_eq!(
        run(&[(6_000, 12), (8_000, 13), (8_000, 14)]),
        (Some(98_000), 3, 0)
    );
    // The end comes first.
    assert_eq!(run(&[(6_000, 10), (6_000, 10)]), (None, 2, 0));
    assert_eq!(run(&[]), (None, 0, 0));
}
