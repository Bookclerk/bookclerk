//! The MP4 a book sample in Opus or AAC opens with ([`head`]).
//!
//! The boxes are those of ISO/IEC 14496-12 for one audio track whose
//! samples all have one size and one duration and lie in one chunk after
//! the index. Nothing in them depends on the encoded audio, so the index is
//! written before the first frame exists.

use crate::sample::{
    opus_lookahead, SampleCodec, SampleLayout, AAC_ENCODER_DELAY, AAC_FRAME_SAMPLES, OPUS_PACKET_MS,
};

/// Ticks per second of an Opus track, whatever rate it is encoded at.
const OPUS_TIMESCALE: u32 = 48_000;

/// The sampling frequency index of each rate AAC can state by one, in Hz,
/// from index 3 (ISO/IEC 14496-3, table 1.18).
const AAC_RATE_INDEX: [(u32, u16); 9] = [
    (48_000, 3),
    (44_100, 4),
    (32_000, 5),
    (24_000, 6),
    (22_050, 7),
    (16_000, 8),
    (12_000, 9),
    (11_025, 10),
    (8_000, 11),
];

/// The unity matrix of `mvhd` and `tkhd`.
const MATRIX: [u32; 9] = [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000];

/// Packets of Opus a player decodes and drops before the one it seeks to,
/// as a negative count: 80 ms, the least the Opus in ISOBMFF specification
/// asks for.
const OPUS_ROLL_PACKETS: i16 = -4;

/// How a layout's track counts time.
struct Timing {
    /// Ticks per second.
    scale: u32,
    /// Ticks in each frame or packet.
    unit: u32,
    /// Ticks of encoder delay at the start, which an edit list skips.
    skip: u32,
    /// Ticks of audio the listener hears.
    heard: u32,
}

impl Timing {
    /// The timing of `layout`: the encoding's rate, or 48 kHz for Opus.
    fn of(layout: &SampleLayout) -> Self {
        let rate = u64::from(layout.encoding.rate_hz);
        let (scale, unit, skip, heard) = match layout.encoding.codec {
            SampleCodec::Opus => {
                let scale = u64::from(OPUS_TIMESCALE);
                let ticks = scale / rate.max(1);
                (
                    scale,
                    scale * u64::from(OPUS_PACKET_MS) / 1000,
                    opus_lookahead(layout.encoding.rate_hz) * ticks,
                    layout.samples.saturating_mul(ticks),
                )
            }
            SampleCodec::Aac | SampleCodec::Mp3 => {
                (rate, AAC_FRAME_SAMPLES, AAC_ENCODER_DELAY, layout.samples)
            }
        };
        Self {
            scale: narrow(scale),
            unit: narrow(unit),
            skip: narrow(skip),
            heard: narrow(heard),
        }
    }
}

/// `value` as 32 bits, or the most they hold. A sample runs ten minutes at
/// most, so none of its counts, sizes or times come near that.
fn narrow(value: u64) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

/// The bytes before the audio of the Opus or AAC sample `layout` describes:
/// `ftyp`, `moov`, and the header of the `mdat` box that holds the audio.
pub(crate) fn head(layout: &SampleLayout) -> Vec<u8> {
    let ftyp = boxed(b"ftyp", &[b"M4A \0\0\0\0M4A mp42isom"]);
    // The chunk offset does not change the index's size: measure it first.
    let moov_len = moov(layout, 0).len();
    let audio = ftyp.len() + moov_len + 8;
    let mut out = ftyp;
    out.extend(moov(layout, narrow(audio as u64)));
    out.extend(narrow(8 + layout.units * layout.unit_bytes).to_be_bytes());
    out.extend_from_slice(b"mdat");
    out
}

/// The `moov` box of `layout`, whose audio starts at byte `audio`.
fn moov(layout: &SampleLayout, audio: u32) -> Vec<u8> {
    let timing = Timing::of(layout);
    let units = narrow(layout.units);
    let mvhd = full_box(
        b"mvhd",
        0,
        &[
            &words(&[0, 0, timing.scale, timing.heard, 0x0001_0000])[..],
            // Full volume, then reserved.
            &[1, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            &[0; 2],
            &words(&MATRIX),
            &[0; 24],
            &words(&[2]),
        ]
        .concat()[..],
    );
    let tkhd = full_box(
        b"tkhd",
        3,
        &[
            &words(&[0, 0, 1, 0, timing.heard, 0, 0, 0, 0x0100_0000])[..],
            &words(&MATRIX),
            &words(&[0, 0]),
        ]
        .concat()[..],
    );
    let elst = full_box(
        b"elst",
        0,
        &words(&[1, timing.heard, timing.skip, 0x0001_0000]),
    );
    let edts = boxed(b"edts", &[&elst]);
    let media = narrow(layout.units.saturating_mul(u64::from(timing.unit)));
    // Language `und`.
    let mdhd = full_box(
        b"mdhd",
        0,
        &words(&[0, 0, timing.scale, media, 0x55c4_0000]),
    );
    let hdlr = full_box(b"hdlr", 0, b"\0\0\0\0soun\0\0\0\0\0\0\0\0\0\0\0\0\0");
    let smhd = full_box(b"smhd", 0, &[0; 4]);
    // The audio is in this file.
    let url = full_box(b"url ", 1, &[]);
    let dref = full_box(b"dref", 0, &[&words(&[1])[..], &url].concat());
    let dinf = boxed(b"dinf", &[&dref]);
    let stsd = full_box(
        b"stsd",
        0,
        &[&words(&[1])[..], &sample_entry(layout, &timing)].concat(),
    );
    let stts = full_box(b"stts", 0, &words(&[1, units, timing.unit]));
    let stsc = full_box(b"stsc", 0, &words(&[1, 1, units, 1]));
    let stsz = full_box(b"stsz", 0, &words(&[narrow(layout.unit_bytes), units]));
    let stco = full_box(b"stco", 0, &words(&[1, audio]));
    let roll = roll_group(layout, units);
    let stbl = boxed(b"stbl", &[&stsd, &stts, &stsc, &stsz, &stco, &roll]);
    let minf = boxed(b"minf", &[&smhd, &dinf, &stbl]);
    let mdia = boxed(b"mdia", &[&mdhd, &hdlr, &minf]);
    let trak = boxed(b"trak", &[&tkhd, &edts, &mdia]);
    boxed(b"moov", &[&mvhd, &trak])
}

/// The boxes that put all `units` packets of an Opus track in one `roll`
/// group ([`OPUS_ROLL_PACKETS`]), as every Opus track must; nothing for AAC.
fn roll_group(layout: &SampleLayout, units: u32) -> Vec<u8> {
    match layout.encoding.codec {
        SampleCodec::Opus => {
            // Version 1: one description, 2 bytes long.
            let description = full_box(
                b"sgpd",
                0x0100_0000,
                &[
                    &b"roll"[..],
                    &words(&[2, 1]),
                    &OPUS_ROLL_PACKETS.to_be_bytes(),
                ]
                .concat(),
            );
            let members = full_box(b"sbgp", 0, &[&b"roll"[..], &words(&[1, units, 1])].concat());
            [description, members].concat()
        }
        SampleCodec::Aac | SampleCodec::Mp3 => Vec::new(),
    }
}

/// The `stsd` entry of `layout`'s encoding: `Opus` with its `dOps`, or
/// `mp4a` with its `esds`.
fn sample_entry(layout: &SampleLayout, timing: &Timing) -> Vec<u8> {
    let encoding = &layout.encoding;
    let (kind, config) = match encoding.codec {
        SampleCodec::Opus => {
            let pre_skip = u16::try_from(timing.skip).unwrap_or(u16::MAX);
            let config = boxed(
                b"dOps",
                &[
                    &[0, encoding.channels],
                    &pre_skip.to_be_bytes(),
                    &encoding.rate_hz.to_be_bytes(),
                    // No gain; mono or stereo in the usual order.
                    &[0, 0, 0],
                ],
            );
            (b"Opus", config)
        }
        SampleCodec::Aac | SampleCodec::Mp3 => (b"mp4a", esds(layout)),
    };
    boxed(
        kind,
        &[
            &[0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0],
            // Channels, 16-bit samples, reserved, the rate in 16.16.
            &[0, encoding.channels, 0, 16, 0, 0, 0, 0],
            &(timing.scale << 16).to_be_bytes(),
            &config,
        ],
    )
}

/// The `esds` box of an AAC-LC track (ISO/IEC 14496-1 descriptors).
fn esds(layout: &SampleLayout) -> Vec<u8> {
    let encoding = &layout.encoding;
    let index = AAC_RATE_INDEX
        .iter()
        .find(|(rate, _)| *rate == encoding.rate_hz)
        .map_or(15, |(_, index)| *index);
    // AudioSpecificConfig: object type 2 (AAC-LC), the rate, the channels.
    let config = (2_u16 << 11) | (index << 7) | (u16::from(encoding.channels) << 3);
    let bitrate = encoding.bitrate_bps.to_be_bytes();
    full_box(
        b"esds",
        0,
        &[
            // The elementary stream, without id or flags.
            &[0x03, 25, 0, 0, 0][..],
            // Its decoder: MPEG-4 audio, no buffer size stated.
            &[0x04, 17, 0x40, 0x15, 0, 0, 0],
            &bitrate,
            &bitrate,
            &[0x05, 2],
            &config.to_be_bytes(),
            // Sync layer settings for MP4 files.
            &[0x06, 1, 2],
        ]
        .concat(),
    )
}

/// `values` as big-endian 32-bit words.
fn words(values: &[u32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_be_bytes())
        .collect()
}

/// A box of type `kind` holding `parts` in order.
fn boxed(kind: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let body: usize = parts.iter().map(|part| part.len()).sum();
    let mut out = Vec::with_capacity(8 + body);
    out.extend(u32::try_from(8 + body).unwrap_or(u32::MAX).to_be_bytes());
    out.extend_from_slice(kind);
    for part in parts {
        out.extend_from_slice(part);
    }
    out
}

/// A full box of type `kind` holding `body`; `flags` has the version in its
/// top byte.
fn full_box(kind: &[u8; 4], flags: u32, body: &[u8]) -> Vec<u8> {
    boxed(kind, &[&flags.to_be_bytes(), body])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SampleEncoding;

    /// Every offered shape of a sample parses as an MP4 whose index states
    /// each frame's place, size and duration, and what is skipped.
    #[test]
    fn the_index_describes_every_frame() {
        for codec in [SampleCodec::Opus, SampleCodec::Aac] {
            for rate_hz in codec.rates() {
                for channels in [1, 2] {
                    let encoding =
                        SampleEncoding::stated(codec, *rate_hz, channels, Some(64_000)).unwrap();
                    let samples = 3 * u64::from(*rate_hz);
                    let layout = SampleLayout::for_samples(encoding, samples).unwrap();
                    let mut file = head(&layout);
                    let first = u64::try_from(file.len()).unwrap();
                    file.resize(usize::try_from(layout.total_bytes()).unwrap(), 0);

                    let dir = tempfile::tempdir().unwrap();
                    let path = dir.path().join("sample.m4a");
                    std::fs::write(&path, &file).unwrap();
                    let audio = bookclerk_mp4::parse_mp4(&path).unwrap().audio;
                    let what = format!("{codec:?} {rate_hz} Hz {channels} ch");
                    assert_eq!(audio.samples.len() as u64, layout.units, "{what}");
                    let timing = Timing::of(&layout);
                    for (at, sample) in (0..).zip(&audio.samples) {
                        assert_eq!(sample.offset, first + at * layout.unit_bytes, "{what}");
                        assert_eq!(u64::from(sample.size), layout.unit_bytes, "{what}");
                        assert_eq!(sample.duration, timing.unit, "{what}");
                    }
                    // One description of four packets back, then every frame in it.
                    let mut roll = b"\0\0\0\x1asgpd\x01\0\0\0roll\0\0\0\x02\0\0\0\x01\xff\xfc\
                        \0\0\0\x1csbgp\0\0\0\0roll\0\0\0\x01"
                        .to_vec();
                    roll.extend(u32::try_from(layout.units).unwrap().to_be_bytes());
                    roll.extend(1_u32.to_be_bytes());
                    let rolls = file.windows(roll.len()).any(|at| at == roll);
                    assert_eq!(rolls, codec == SampleCodec::Opus, "{what}");
                    assert_eq!(timing.heard, 3 * timing.scale, "{what}");
                    assert!(
                        u64::from(timing.skip) + u64::from(timing.heard)
                            <= layout.units * u64::from(timing.unit),
                        "{what}: the frames hold what is heard"
                    );
                }
            }
        }
    }
}
