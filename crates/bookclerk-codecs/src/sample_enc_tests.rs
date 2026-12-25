//! Tests of sample encodings and their stated sizes.

use super::*;

/// Every rate and channel count a format encodes at.
fn shapes(codec: SampleCodec) -> Vec<(u32, u8)> {
    codec
        .rates()
        .iter()
        .flat_map(|rate| [(*rate, 1), (*rate, 2)])
        .collect()
}

/// A tone of `frames` frames with `channels` interleaved channels.
fn tone(frames: usize, channels: u8) -> Vec<i16> {
    (0..frames)
        .flat_map(|n| {
            let value = if (n / 20) % 2 == 0 { 3_000 } else { -3_000 };
            std::iter::repeat_n(value, usize::from(channels))
        })
        .collect()
}

/// Encodes `frames` frames of a tone at `source_hz` in `encoding`, fed in
/// pieces, held to `layout` when one is given.
fn encode(
    encoding: SampleEncoding,
    source_hz: u32,
    frames: usize,
    layout: Option<SampleLayout>,
) -> Vec<u8> {
    let mut encoder = SampleEncoder::new(encoding, source_hz, layout).unwrap();
    let pcm = tone(frames, encoding.channels);
    let mut out = Vec::new();
    for part in pcm.chunks(10_000 * usize::from(encoding.channels)) {
        out.extend(encoder.push(part).unwrap());
    }
    out.extend(encoder.finish().unwrap());
    out
}

/// The MP3 frames in `bytes`, walked by their headers: how many there are
/// (the Info frame not counted) and every length seen.
fn mp3_frames(bytes: &[u8], frame_bytes: usize) -> (u64, std::collections::BTreeSet<usize>) {
    let mut at = 0;
    let mut frames = 0;
    let mut lengths = std::collections::BTreeSet::new();
    while let Some(header) = bytes.get(at..at + 4) {
        assert_eq!(header[0], 0xff, "a frame header at {at}");
        assert_eq!((header[2] >> 1) & 1, 0, "no padded frame");
        let mpeg1 = header[1] & 0b0001_1000 == 0b0001_1000;
        let mono = header[3] >> 6 == 0b11;
        let side = match (mpeg1, mono) {
            (true, true) => 17,
            (true, false) => 32,
            (false, true) => 9,
            (false, false) => 17,
        };
        if bytes.get(at + 4 + side..at + 8 + side) != Some(b"Info".as_slice()) {
            frames += 1;
        }
        lengths.insert(frame_bytes);
        at += frame_bytes;
    }
    assert_eq!(at, bytes.len(), "the stream ends on a frame boundary");
    (frames, lengths)
}

/// The ADTS frames in `bytes`: how many, and every length their headers
/// state.
fn adts_frames(bytes: &[u8]) -> (u64, std::collections::BTreeSet<usize>) {
    let mut at = 0;
    let mut frames = 0;
    let mut lengths = std::collections::BTreeSet::new();
    while let Some(header) = bytes.get(at..at + 7) {
        assert_eq!(header[0], 0xff, "an ADTS sync at {at}");
        assert_eq!(header[1] & 0xf6, 0xf0, "ADTS, layer 0");
        let length = (usize::from(header[3] & 0b11) << 11)
            | (usize::from(header[4]) << 3)
            | usize::from(header[5] >> 5);
        assert!(length > 7);
        lengths.insert(length);
        frames += 1;
        at += length;
    }
    assert_eq!(at, bytes.len(), "the stream ends on a frame boundary");
    (frames, lengths)
}

/// One Ogg page: its flags, granule position and packets.
struct Page {
    /// Header type flags.
    flags: u8,
    /// Granule position.
    granule: u64,
    /// Packet lengths.
    packets: Vec<usize>,
}

/// The pages of an Ogg stream, each checksum checked.
fn ogg_pages(bytes: &[u8]) -> Vec<Page> {
    let mut at = 0;
    let mut pages = Vec::new();
    let mut sequence = 0;
    while at < bytes.len() {
        assert_eq!(&bytes[at..at + 4], b"OggS", "a page at {at}");
        let segments = usize::from(bytes[at + 26]);
        let lacing = &bytes[at + 27..at + 27 + segments];
        let body: usize = lacing.iter().map(|value| usize::from(*value)).sum();
        let end = at + 27 + segments + body;
        let mut page = bytes[at..end].to_vec();
        let stated = u32::from_le_bytes(page[22..26].try_into().unwrap());
        page[22..26].copy_from_slice(&[0; 4]);
        assert_eq!(ogg_crc(&page), stated, "page {sequence} checksum");
        assert_eq!(
            u32::from_le_bytes(page[18..22].try_into().unwrap()),
            sequence
        );
        let mut packets = Vec::new();
        let mut packet = 0;
        for value in lacing {
            packet += usize::from(*value);
            if *value < 255 {
                packets.push(packet);
                packet = 0;
            }
        }
        pages.push(Page {
            flags: page[5],
            granule: u64::from_le_bytes(page[6..14].try_into().unwrap()),
            packets,
        });
        sequence += 1;
        at = end;
    }
    pages
}

/// Decodes `bytes` with the decode front and returns its rate, channels and
/// frames.
fn decode(bytes: Vec<u8>) -> (u32, u16, usize) {
    let mut shape = (0, 0);
    let mut samples = 0;
    crate::decode_pcm_bytes(
        bytes,
        crate::OutChannels::SourceUpToStereo,
        |format, pcm| {
            shape = (format.sample_rate, format.channels);
            samples += pcm.len();
            Ok(())
        },
    )
    .unwrap();
    (shape.0, shape.1, samples / usize::from(shape.1.max(1)))
}

#[test]
fn an_mp3_sample_has_the_size_its_layout_states() {
    for (rate, channels) in shapes(SampleCodec::Mp3) {
        for bps in [Some(8_000), None, Some(400_000)] {
            let encoding =
                SampleEncoding::stated(SampleCodec::Mp3, rate, channels.into(), bps).unwrap();
            for seconds in [0_u64, 1, 7] {
                let samples = seconds * u64::from(rate);
                let layout = SampleLayout::for_samples(encoding, samples).unwrap();
                let frames = usize::try_from(samples).unwrap();
                let frame_bytes = usize::try_from(layout.unit_bytes).unwrap();
                let plain = encode(encoding, rate, frames, None);
                let (written, _) = mp3_frames(&plain, frame_bytes);
                assert!(
                    written <= layout.units && layout.units - written <= 2,
                    "{rate} Hz {channels} ch {bps:?}: layout {}, LAME wrote {written}",
                    layout.units
                );
                let exact = encode(encoding, rate, frames, Some(layout));
                assert_eq!(u64::try_from(exact.len()).unwrap(), layout.total_bytes());
                assert_eq!(
                    mp3_frames(&exact, frame_bytes).0,
                    layout.units,
                    "{rate} {channels} {bps:?} {seconds} {:02x?}",
                    &exact[..40]
                );
                let at = 4 + match (rate >= 32_000, channels) {
                    (true, 1) => 17,
                    (true, _) => 32,
                    (false, 1) => 9,
                    (false, _) => 17,
                };
                assert_eq!(&exact[at..at + 4], b"Info");
                let count = u32::from_be_bytes(exact[at + 8..at + 12].try_into().unwrap());
                assert_eq!(u64::from(count), layout.units);
            }
        }
    }
}

#[test]
fn an_aac_sample_has_the_size_its_layout_states() {
    for (rate, channels) in shapes(SampleCodec::Aac) {
        for bps in [Some(8_000), None, Some(400_000)] {
            let encoding =
                SampleEncoding::stated(SampleCodec::Aac, rate, channels.into(), bps).unwrap();
            for seconds in [0_u64, 1, 7] {
                let samples = seconds * u64::from(rate);
                let layout = SampleLayout::for_samples(encoding, samples).unwrap();
                let frames = usize::try_from(samples).unwrap();
                let plain = encode(encoding, rate, frames, None);
                let (written, lengths) = adts_frames(&plain);
                assert_eq!(
                    lengths.into_iter().collect::<Vec<_>>(),
                    vec![usize::try_from(layout.unit_bytes).unwrap()],
                    "{rate} Hz {channels} ch at {} bit/s: one frame length",
                    encoding.bitrate_bps
                );
                assert_eq!(written, layout.units, "{rate} Hz {channels} ch");
                let exact = encode(encoding, rate, frames, Some(layout));
                assert_eq!(u64::try_from(exact.len()).unwrap(), layout.total_bytes());
                assert_eq!(adts_frames(&exact).0, layout.units);
            }
        }
    }
}

#[test]
fn an_opus_sample_has_the_size_its_layout_states() {
    for (rate, channels) in shapes(SampleCodec::Opus) {
        for bps in [Some(1_000), None, Some(400_000)] {
            let encoding =
                SampleEncoding::stated(SampleCodec::Opus, rate, channels.into(), bps).unwrap();
            for seconds in [0_u64, 1, 7] {
                let samples = seconds * u64::from(rate);
                let layout = SampleLayout::for_samples(encoding, samples).unwrap();
                let frames = usize::try_from(samples).unwrap();
                let exact = encode(encoding, rate, frames, Some(layout));
                assert_eq!(
                    u64::try_from(exact.len()).unwrap(),
                    layout.total_bytes(),
                    "{rate} Hz {channels} ch {seconds} s"
                );
                let pages = ogg_pages(&exact);
                assert_eq!(pages[0].flags, BEGINNING_OF_STREAM);
                let last = pages.last().unwrap();
                assert_eq!(last.flags, END_OF_STREAM);
                let scale = 48_000 / u64::from(rate);
                assert_eq!(
                    last.granule,
                    (opus_lookahead(rate) + samples) * scale,
                    "the last page ends at the last sample"
                );
                let packets: Vec<usize> = pages[2..]
                    .iter()
                    .flat_map(|page| page.packets.clone())
                    .collect();
                assert_eq!(u64::try_from(packets.len()).unwrap(), layout.units);
                assert!(packets
                    .iter()
                    .all(|len| u64::try_from(*len).unwrap() == layout.unit_bytes));
                // Granules never go back.
                assert!(pages
                    .windows(2)
                    .all(|pair| pair[0].granule <= pair[1].granule));
            }
        }
    }
}

#[test]
fn a_stream_longer_than_stated_is_cut_to_its_layout() {
    for codec in SampleCodec::PREFERRED {
        let encoding = SampleEncoding::for_source(codec, 24_000, 2, Some(48_000));
        let layout = SampleLayout::for_samples(encoding, 24_000).unwrap();
        let exact = encode(encoding, 24_000, 72_000, Some(layout));
        assert_eq!(
            u64::try_from(exact.len()).unwrap(),
            layout.total_bytes(),
            "{codec:?}"
        );
    }
}

#[test]
fn a_resampled_sample_keeps_its_layout() {
    // 44.1 kHz comes out at 32 kHz in MP3 and 48 kHz in Opus.
    for codec in SampleCodec::PREFERRED {
        let encoding = SampleEncoding::for_source(codec, 44_100, 1, Some(64_000));
        let layout = SampleLayout::of(encoding, 0, Some(3_000), 300_000).unwrap();
        let exact = encode(encoding, 44_100, 3 * 44_100, Some(layout));
        assert_eq!(u64::try_from(exact.len()).unwrap(), layout.total_bytes());
    }
}

#[test]
fn every_format_decodes_to_its_running_time() {
    for codec in SampleCodec::PREFERRED {
        for channels in [1_u8, 2] {
            let encoding = SampleEncoding::for_source(codec, 48_000, channels.into(), None);
            let layout = SampleLayout::of(encoding, 0, Some(4_000), 300_000).unwrap();
            let bytes = encode(encoding, 48_000, 4 * 48_000, Some(layout));
            let (rate, got_channels, frames) = decode(bytes);
            assert_eq!(rate, encoding.rate_hz, "{codec:?}");
            assert_eq!(got_channels, u16::from(channels), "{codec:?}");
            #[allow(clippy::cast_precision_loss)]
            let seconds = frames as f64 / f64::from(rate);
            assert!(
                (3.9..4.4).contains(&seconds),
                "{codec:?} {channels} ch: {seconds} s"
            );
        }
    }
}

#[test]
fn a_padded_opus_packet_decodes_as_it_did() {
    let mut encoder = kodecs_opus::Encoder::new(48_000, 1, Application::Audio).unwrap();
    encoder.set_bitrate(24_000).unwrap();
    let tone: Vec<f32> = (0..960_u16)
        .map(|at| (f32::from(at) * 0.05).sin() * 0.5)
        .collect();
    let mut packet = vec![0; 1_275];
    let len = encoder.encode_float(&tone, &mut packet).unwrap();
    packet.truncate(len);
    let decode = |packet: &[u8]| {
        let mapping = kodecs_opus::Mapping::family0(1).unwrap();
        let mut decoder = kodecs_opus::Decoder::new(48_000, &mapping).unwrap();
        let mut pcm = vec![0.0_f32; 960];
        assert_eq!(decoder.decode_float(packet, &mut pcm).unwrap(), 960);
        pcm
    };
    let plain = decode(&packet);
    // Past every length that takes one more byte to state.
    for missing in 0..=800 {
        let padded = pad_packet(&packet, len + missing).unwrap();
        assert_eq!(padded.len(), len + missing);
        assert_eq!(
            kodecs_opus::packet::frame_sizes(&padded).unwrap(),
            [len - 1],
            "{missing} bytes missing"
        );
        assert_eq!(decode(&padded), plain, "{missing} bytes missing");
    }
}

#[test]
fn opus_packets_that_cannot_be_padded_are_refused() {
    assert!(pad_packet(&[], 10).is_err());
    assert!(pad_packet(&[0x78; 11], 10).is_err());
    // Two frames of one size (code 1).
    assert!(pad_packet(&[0x79, 1, 1], 10).is_err());
}
